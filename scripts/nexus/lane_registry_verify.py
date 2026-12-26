#!/usr/bin/env python3
"""Verify a Nexus registry summary, local manifests, overlay and optional archive.

Requires Python 3.11+ and the checkout's Python SDK sources. All checks are
read-only and use the supplied local paths.
"""

from __future__ import annotations

import argparse
import json
import sys
import tarfile
from dataclasses import dataclass
from hashlib import blake2b, sha256
from pathlib import Path
from typing import Dict, Iterable, List, Optional

if __package__:
    from .lane_registry_manifest import read_manifest
else:
    from lane_registry_manifest import read_manifest


class VerificationError(RuntimeError):
    """Raised when bundle verification fails."""


@dataclass(frozen=True)
class ManifestRecord:
    alias: str
    slug: str
    path: Path
    sha256_hex: str
    blake2b_hex: str
    privacy_commitments: List[Dict[str, object]]


def parse_args(argv: Optional[Iterable[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Verify Nexus lane registry bundles by checking digests and overlay metadata.",
    )
    parser.add_argument(
        "--bundle-dir",
        type=Path,
        help="Directory containing the bundle contents. Defaults to the summary parent directory.",
    )
    parser.add_argument(
        "--summary",
        type=Path,
        help="Path to summary.json. Defaults to <bundle-dir>/summary.json.",
    )
    parser.add_argument(
        "--require-archive",
        action="store_true",
        help="Require an archive in addition to the local bundle.",
    )
    parser.add_argument(
        "--verify-archive",
        action="store_true",
        help="Require an archive and check its complete contents against the local bundle.",
    )
    return parser.parse_args(list(argv) if argv is not None else None)


def resolve_path(raw: Optional[str], base_dir: Path) -> Optional[Path]:
    if raw is None:
        return None
    if not isinstance(raw, str) or not raw:
        raise VerificationError("expected a nonempty file path")
    candidate = Path(raw)
    if not candidate.is_absolute():
        candidate = (base_dir / candidate).resolve()
    return candidate


def _unique_fields(pairs):
    """Read a single unambiguous value for each registry record field."""
    record = {}
    for key, value in pairs:
        if key in record:
            raise VerificationError(f"duplicate registry field {key!r}")
        record[key] = value
    return record


def load_summary(summary_path: Path) -> Dict:
    try:
        value = json.loads(summary_path.read_text(encoding="utf-8"), object_pairs_hook=_unique_fields)
        if not isinstance(value, dict):
            raise VerificationError("expected a registry summary object")
        return value
    except FileNotFoundError as err:
        raise VerificationError(f"summary file {summary_path} does not exist") from err
    except json.JSONDecodeError as err:
        raise VerificationError(f"failed to parse {summary_path}: {err}") from err


def collect_manifests(summary: Dict, base_dir: Path) -> list[ManifestRecord]:
    manifests = summary.get("manifests")
    if not isinstance(manifests, list) or not manifests:
        raise VerificationError("summary contains no manifest entries")
    records: list[ManifestRecord] = []
    aliases = set()
    for entry in manifests:
        if not isinstance(entry, dict):
            raise VerificationError("expected a manifest record")
        alias = entry.get("alias")
        slug = entry.get("slug")
        path_raw = entry.get("path")
        sha_hex = entry.get("sha256")
        blake_hex = entry.get("blake2b")
        if not all(isinstance(v, str) and v for v in (alias, slug, path_raw, sha_hex, blake_hex)):
            raise VerificationError(f"incomplete manifest entry: {entry}")
        if alias in aliases:
            raise VerificationError(f"duplicate lane in registry summary: {alias}")
        aliases.add(alias)
        path = resolve_path(path_raw, base_dir)
        assert path is not None
        records.append(
            ManifestRecord(
                alias=str(alias),
                slug=str(slug),
                path=path,
                sha256_hex=str(sha_hex),
                blake2b_hex=str(blake_hex),
                privacy_commitments=entry.get("privacy_commitments", []),
            ),
        )
    return records


def verify_manifest(record: ManifestRecord) -> bytes:
    if not record.path.exists():
        raise VerificationError(f"manifest file {record.path} is missing")
    try:
        alias, payload, expected_commits = read_manifest(record.path)
    except (OSError, ValueError) as err:
        raise VerificationError(f"invalid manifest {record.path}: {err}") from err
    if record.alias != alias:
        raise VerificationError(
            f"alias mismatch for {record.path}: summary={record.alias!r}, manifest={alias!r}",
        )
    if record.slug != alias or record.path.name != f"{alias}.manifest.json":
        raise VerificationError(f"manifest filename and slug must preserve lane alias {alias!r}")
    sha_hex = sha256(payload).hexdigest()
    blake_hex = blake2b(payload, digest_size=32).hexdigest()
    if sha_hex != record.sha256_hex or blake_hex != record.blake2b_hex:
        raise VerificationError(
            f"digest mismatch for {record.path}: got sha256={sha_hex}, blake2b={blake_hex}",
        )
    if record.privacy_commitments != expected_commits:
        raise VerificationError(
            f"privacy_commitments summary for {record.path} does not match manifest contents",
        )
    return payload


def verify_overlay(summary: Dict, base_dir: Path) -> Optional[bytes]:
    overlay_info = summary.get("governance_overlay") or {}
    if not isinstance(overlay_info, dict):
        raise VerificationError("expected a governance overlay record")
    overlay_path = resolve_path(overlay_info.get("path"), base_dir)
    modules = overlay_info.get("modules") or {}
    default_module = overlay_info.get("default_module")
    if overlay_path is None:
        if modules or default_module:
            raise VerificationError("overlay metadata present but `path` is missing")
        return
    if not overlay_path.exists():
        raise VerificationError(f"overlay file {overlay_path} is missing")
    try:
        payload = overlay_path.read_bytes()
        overlay_payload = json.loads(payload.decode("utf-8"), object_pairs_hook=_unique_fields)
        if not isinstance(overlay_payload, dict):
            raise VerificationError("expected a governance overlay object")
    except json.JSONDecodeError as err:
        raise VerificationError(f"{overlay_path} is not valid JSON: {err}") from err
    on_disk_modules = overlay_payload.get("modules") or {}
    if modules != on_disk_modules:
        raise VerificationError(
            f"overlay module set in summary differs from {overlay_path}",
        )
    overlay_default = overlay_payload.get("default_module")
    if default_module != overlay_default:
        raise VerificationError(
            f"overlay default_module mismatch: summary={default_module!r}, file={overlay_default!r}",
        )
    return payload


def verify_archive(
    summary: Dict, base_dir: Path, strict: bool, deep: bool, files: dict[str, bytes]
) -> None:
    """Compare the exact distribution with verified bytes, without extracting it."""
    raw = summary.get("bundle_path")
    if raw is None:
        if strict or deep:
            raise VerificationError("an archive is required but the summary has no bundle_path")
        return
    if not isinstance(raw, str) or not raw:
        raise VerificationError("summary bundle_path is invalid")
    archive = resolve_path(raw, base_dir)
    if not archive.is_file():
        raise VerificationError(f"bundle archive {archive} is missing")
    if not deep:
        return
    # A relocated archive retains the original wrapper directory name.
    # Match its payload by relative names, independent of the extraction path.
    directories = {"", "manifests", "cache"}
    pending = dict(files)
    root = None
    with tarfile.open(archive, "r:*") as tar:
        for member in tar:
            prefix, _, name = member.name.partition("/")
            if root is None:
                root = prefix
            if prefix != root or prefix in ("", ".", ".."):
                raise VerificationError("expected one bundle directory")
            if name in directories and member.isdir():
                directories.remove(name)
                continue
            expected = pending.pop(name, None)
            if expected is None or not member.isfile():
                raise VerificationError(f"unexpected or duplicate archive entry {member.name}")
            if member.size != len(expected):
                raise VerificationError(f"archive length differs for {member.name}")
            with tar.extractfile(member) as stream:
                if stream.read() != expected:
                    raise VerificationError(f"archive bytes differ for {member.name}")
    if directories or pending:
        missing = sorted(directories | pending.keys())
        raise VerificationError(f"incomplete registry archive, missing {missing}")


def verify_bundle(args: argparse.Namespace) -> None:
    summary_path: Path
    if args.summary:
        summary_path = args.summary.expanduser().resolve()
    elif args.bundle_dir:
        summary_path = (args.bundle_dir / "summary.json").expanduser().resolve()
    else:
        raise VerificationError("must provide --summary or --bundle-dir")
    summary = load_summary(summary_path)
    base_dir = (args.bundle_dir or summary_path.parent).expanduser().resolve()
    records = collect_manifests(summary, base_dir)
    bundle = records[0].path.parent.parent
    if args.bundle_dir and bundle != base_dir:
        raise VerificationError("summary does not describe the selected bundle directory")
    portable = dict(summary, bundle_path=None, manifests=[])
    files = {}
    for record, entry in zip(records, summary["manifests"], strict=True):
        name = f"manifests/{record.alias}.manifest.json"
        if record.path != bundle / name:
            raise VerificationError("manifest is outside the selected registry")
        files[name] = verify_manifest(record)
        portable["manifests"].append(dict(entry, path=name))
    overlay = verify_overlay(summary, base_dir)
    if overlay is not None:
        name = "cache/governance_catalog.json"
        if resolve_path(summary["governance_overlay"]["path"], base_dir) != bundle / name:
            raise VerificationError("governance overlay is outside the selected registry")
        files[name] = overlay
        portable["governance_overlay"] = dict(summary["governance_overlay"], path=name)
    summary_name = summary_path.name if summary_path.parent == bundle else "summary.json"
    files[summary_name] = (json.dumps(portable, indent=2) + "\n").encode("utf-8")
    verify_archive(summary, base_dir, args.require_archive, args.verify_archive, files)


def main(argv: Optional[Iterable[str]] = None) -> int:
    args = parse_args(argv)
    try:
        verify_bundle(args)
    except (VerificationError, OSError, ValueError, tarfile.TarError, EOFError) as err:
        print(f"[nexus] lane registry verification failed: {err}", file=sys.stderr)
        return 1
    print("[nexus] lane registry verification succeeded")
    return 0


if __name__ == "__main__":  # pragma: no cover
    raise SystemExit(main())
