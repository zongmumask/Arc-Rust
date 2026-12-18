#!/usr/bin/env python3
"""Verify checked-in PDFium artifact manifests against pdfium-revision.toml.

Stdlib-only (Python 3.11+). Exit codes:
  0  all requested targets verified
  1  verification failure (missing/mismatched artifact, manifest, or hash)
  2  usage/configuration error (bad target, unreadable revision manifest)
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REVISION_MANIFEST = ROOT / "pdfium" / "pdfium-revision.toml"
EXPECTED_SCHEMA_VERSION = 2
HEX_SHA256 = re.compile(r"^[0-9a-f]{64}$")


class CheckError(Exception):
    """A verification failure with a user-facing message."""


def load_revision_manifest() -> dict:
    try:
        with REVISION_MANIFEST.open("rb") as fh:
            return tomllib.load(fh)
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise CheckError(f"cannot read {REVISION_MANIFEST}: {exc}") from exc


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    try:
        with path.open("rb") as fh:
            for chunk in iter(lambda: fh.read(1024 * 1024), b""):
                digest.update(chunk)
    except OSError as exc:
        raise CheckError(f"cannot read {path}: {exc}") from exc
    return digest.hexdigest()


def gn_args_for(config: dict, target: str) -> dict:
    """Mirror scripts/build-pdfium: common + OS/target overrides + target os/cpu."""
    cfg = config["targets"][target]
    args = dict(config.get("gn", {}).get("common", {}))
    os_name = cfg["os"]
    args.update(config.get("gn", {}).get(os_name, {}))
    if os_name in {"mac", "ios"}:
        args.update(config.get("gn", {}).get("apple", {}))
    if os_name == "ios":
        args.update(config.get("gn", {}).get("ios", {}))
    args.update(config.get("gn", {}).get(target, {}))
    args["target_os"] = os_name
    args["target_cpu"] = cfg["cpu"]
    if cfg.get("environment"):
        args["target_environment"] = cfg["environment"]
    return args


def need(mapping: dict, key: str, label: str):
    if key not in mapping:
        raise CheckError(f"{label}: missing field '{key}'")
    return mapping[key]


def as_sha256(value: object, label: str) -> str:
    if not isinstance(value, str) or not HEX_SHA256.fullmatch(value):
        raise CheckError(f"{label}: invalid SHA-256 value {value!r}")
    return value


def check_target(config: dict, target: str, root: Path | None = None) -> list[str]:
    """Verify one target. Returns human-readable success lines."""
    targets = config.get("targets", {})
    if target not in targets:
        raise CheckError(f"unknown target '{target}' (see scripts/build-pdfium --list-targets)")

    artifact_cfg = config.get("artifacts", {})
    root = root if root is not None else ROOT / artifact_cfg.get("root", "artifacts/pdfium")
    root = root.resolve()
    artifact_dir = root / target
    manifest_path = artifact_dir / artifact_cfg.get("manifest", "manifest.json")
    if not manifest_path.is_file():
        raise CheckError(
            f"{target}: missing {manifest_path.relative_to(ROOT)} — "
            f"run: scripts/build-pdfium --target {target}"
        )
    try:
        data = json.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        raise CheckError(f"{target}: cannot parse {manifest_path}: {exc}") from exc
    if not isinstance(data, dict):
        raise CheckError(f"{target}: manifest root must be a JSON object")

    label = f"{target} {manifest_path.relative_to(ROOT)}"
    lines: list[str] = []

    schema = need(data, "schema_version", label)
    if schema != EXPECTED_SCHEMA_VERSION:
        raise CheckError(f"{label}: schema_version {schema!r}, expected {EXPECTED_SCHEMA_VERSION}")

    # The revision manifest is the source of truth; its own hash is recorded so
    # a rebuilt artifact cannot silently outlive a revision/GN-args change.
    source_sha = sha256_file(REVISION_MANIFEST)
    recorded_source_sha = as_sha256(
        need(data, "manifest_sha256_source", label), f"{label}: manifest_sha256_source"
    )
    if recorded_source_sha != source_sha:
        raise CheckError(
            f"{label}: manifest_sha256_source {recorded_source_sha} != current "
            f"{source_sha} — rebuild artifacts after changing {REVISION_MANIFEST.name}"
        )
    lines.append(f"  revision manifest SHA-256 matches ({source_sha})")

    expected_revision = need(config.get("pdfium", {}), "revision", "pdfium-revision.toml")
    pdfium = need(data, "pdfium", label)
    actual_revision = need(pdfium, "revision", f"{label}: pdfium")
    if actual_revision != expected_revision:
        raise CheckError(
            f"{label}: pdfium.revision {actual_revision!r} != pinned {expected_revision!r}"
        )
    expected_url = config["pdfium"].get("url")
    if expected_url is not None and need(pdfium, "url", f"{label}: pdfium") != expected_url:
        raise CheckError(f"{label}: pdfium.url does not match the pinned source URL")
    lines.append(f"  PDFium revision matches ({expected_revision})")

    expected_args = gn_args_for(config, target)
    actual_args = need(data, "gn_args", label)
    if actual_args != expected_args:
        missing = {k: v for k, v in expected_args.items() if actual_args.get(k) != v}
        extra = {k: v for k, v in actual_args.items() if k not in expected_args}
        raise CheckError(
            f"{label}: gn_args mismatch; differing keys={sorted(missing)}, "
            f"unexpected keys={sorted(extra)}"
        )
    lines.append(f"  target/GN args match ({len(expected_args)} keys)")

    patches = need(config["targets"][target], "patches", f"targets.{target}")
    if need(data, "patches", label) != patches:
        raise CheckError(f"{label}: patches do not match the configured patch list")
    lines.append("  patch list matches")

    dirty = need(data, "source_worktree_dirty", label)
    if not isinstance(dirty, list) or any(not isinstance(entry, str) for entry in dirty):
        raise CheckError(f"{label}: source_worktree_dirty must be a list of strings")
    # A minimal PDFium checkout omits some test resources; their deletion cannot
    # affect the built archive or exported headers. Anything else (source,
    # headers, build files, patches) invalidates the artifact.
    benign = [
        entry for entry in dirty
        if re.fullmatch(r"D\s+testing/resources/.+\.pdf", entry)
    ]
    unexpected = [entry for entry in dirty if entry not in benign]
    if unexpected:
        raise CheckError(f"{label}: source_worktree_dirty has unexpected changes: {unexpected}")
    lines.append(
        f"  source worktree clean apart from {len(benign)} deleted test fixture(s)"
        if benign else "  source worktree clean at build time"
    )

    # P1: the exported internal header mirror must match the manifest exactly.
    # Consumers compile extension C++ against this mirror, never a live source tree.
    artifacts_cfg = config.get("artifacts", {})
    expected_internal = need(
        data.get("artifacts", {}), "internal_headers_dir", f"{label}: artifacts"
    )
    internal_dir = ROOT / expected_internal
    if not internal_dir.is_dir():
        raise CheckError(f"{label}: internal header mirror missing: {internal_dir}")
    recorded_hashes = need(
        data["artifacts"], "internal_headers_sha256", f"{label}: artifacts"
    )
    if not isinstance(recorded_hashes, dict):
        raise CheckError(f"{label}: internal_headers_sha256 must be a mapping")
    actual_files = sorted(
        (p.relative_to(internal_dir).as_posix(), p)
        for p in internal_dir.rglob("*")
        if p.is_file()
    )
    actual = {name for name, _ in actual_files}
    if actual != set(recorded_hashes):
        missing = sorted(set(recorded_hashes) - actual)
        extra = sorted(actual - set(recorded_hashes))
        raise CheckError(
            f"{label}: internal header mirror drift: missing={missing[:5]} extra={extra[:5]}"
        )
    for name, path in actual_files:
        if sha256_file(path) != as_sha256(recorded_hashes[name], f"{label}: {name}"):
            raise CheckError(f"{label}: internal header hash mismatch: {name}")
    lines.append(f"  internal header mirror matches ({len(actual)} headers)")

    harfbuzz_cfg = config.get("harfbuzz", {})
    if need(data, "harfbuzz", label).get("enabled") != harfbuzz_cfg.get("enabled", False):
        raise CheckError(f"{label}: harfbuzz.enabled does not match the pinned config")
    lines.append("  HarfBuzz config matches")

    artifacts = need(data, "artifacts", label)
    expected_lib = artifact_dir / config["targets"][target].get(
        "lib_filename", artifact_cfg.get("lib_filename", "libpdfium.a")
    )
    recorded_lib = need(artifacts, "lib", f"{label}: artifacts")
    lib_path = (ROOT / recorded_lib).resolve() if not Path(recorded_lib).is_absolute() else Path(recorded_lib)
    if lib_path != expected_lib.resolve():
        raise CheckError(f"{label}: artifacts.lib {recorded_lib!r} != expected {expected_lib}")
    if not lib_path.is_file():
        raise CheckError(f"{label}: static library missing: {lib_path}")
    actual_lib_sha = sha256_file(lib_path)
    expected_lib_sha = as_sha256(
        need(artifacts, "lib_sha256", f"{label}: artifacts"), f"{label}: artifacts.lib_sha256"
    )
    if actual_lib_sha != expected_lib_sha:
        raise CheckError(
            f"{label}: lib_sha256 {expected_lib_sha} != actual {actual_lib_sha} for {lib_path}"
        )
    lines.append(f"  library SHA-256 matches ({actual_lib_sha})")

    headers_dir = artifact_dir / artifact_cfg.get("headers_subdir", "include")
    recorded_headers_dir = need(artifacts, "headers_dir", f"{label}: artifacts")
    if (ROOT / recorded_headers_dir).resolve() != headers_dir.resolve():
        raise CheckError(
            f"{label}: artifacts.headers_dir {recorded_headers_dir!r} != expected {headers_dir}"
        )
    if not headers_dir.is_dir():
        raise CheckError(f"{label}: headers directory missing: {headers_dir}")
    recorded_headers = need(artifacts, "headers_sha256", f"{label}: artifacts")
    if not isinstance(recorded_headers, dict) or not recorded_headers:
        raise CheckError(f"{label}: artifacts.headers_sha256 must be a non-empty object")
    # Only the public C headers consumed by the Rust FFI crate are required;
    # extra headers in the artifact directory are fine but must hash-match.
    required_headers = {
        "fpdfview.h", "fpdf_text.h", "fpdf_doc.h", "fpdf_annot.h", "fpdf_edit.h",
        "fpdf_formfill.h", "fpdf_searchex.h", "fpdf_ppo.h", "fpdf_catalog.h",
    }
    for name in sorted(required_headers | set(recorded_headers)):
        expected = as_sha256(recorded_headers.get(name), f"{label}: header {name}")
        header = headers_dir / name
        if not header.is_file():
            raise CheckError(f"{label}: recorded header missing: {header}")
        actual = sha256_file(header)
        if actual != expected:
            raise CheckError(f"{label}: header SHA-256 mismatch for {name}: {expected} != {actual}")
    lines.append(f"  {len(recorded_headers)} header SHA-256 values match")
    return lines


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--target",
        action="append",
        help="artifact target to verify (repeatable); default: every configured target",
    )
    parser.add_argument(
        "--root",
        help="artifact root (default: artifacts.root from pdfium-revision.toml); "
             "use prebuilt/pdfium for Git-tracked libraries",
    )
    args = parser.parse_args()

    try:
        config = load_revision_manifest()
        root = (ROOT / args.root).resolve() if args.root else None
        targets = args.target or list(config.get("targets", {}))
        if not targets:
            raise CheckError("no targets configured in pdfium-revision.toml")
        for target in targets:
            print(f"CHECK {target}")
            for line in check_target(config, target, root):
                print(line)
            print(f"PASS  {target}")
    except CheckError as exc:
        print(f"FAIL  {exc}", file=sys.stderr)
        return 1
    print(f"PASS  {len(targets)} target(s) verified")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
