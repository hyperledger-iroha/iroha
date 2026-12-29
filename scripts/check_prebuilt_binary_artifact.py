#!/usr/bin/env python3
"""Create or verify the exact four-binary PR artifact manifest."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import stat
import sys
from pathlib import Path
from typing import Any, Sequence


FILES = ("iroha", "iroha3d", "kagami", "koto")
MANIFEST = "prebuilt_binary_manifest.v1.json"
SCHEMA_VERSION = 1
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
MAX_BINARY_BYTES = 4 * 1024 * 1024 * 1024
MAX_QUALIFICATION_BYTES = 64 * 1024


class ContractError(ValueError):
    """The artifact does not satisfy its closed byte-identity contract."""


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("create", "verify"))
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument(
        "--qualification",
        type=Path,
        default=Path("ci/authenticated_cargo_lock.json"),
    )
    args = parser.parse_args(argv)
    if COMMIT.fullmatch(args.source_commit) is None:
        parser.error("--source-commit must be a lowercase 40-character commit")
    return args


def canonical_bytes(value: Any) -> bytes:
    """Return the one canonical JSON representation used by the manifest."""

    return (
        json.dumps(value, ensure_ascii=True, separators=(",", ":"), sort_keys=True)
        + "\n"
    ).encode("ascii")


def stable_file(path: Path, *, maximum: int, label: str) -> tuple[bytes, os.stat_result]:
    """Read one bounded, singly linked ordinary file without replacement."""

    before = path.lstat()
    if (
        not stat.S_ISREG(before.st_mode)
        or before.st_nlink != 1
        or before.st_size < 1
        or before.st_size > maximum
    ):
        raise ContractError(f"{label} must be a bounded singly linked regular file")
    payload = path.read_bytes()
    after = path.lstat()
    fields = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    if any(getattr(before, name) != getattr(after, name) for name in fields):
        raise ContractError(f"{label} changed while read")
    if len(payload) != before.st_size:
        raise ContractError(f"{label} byte length changed while read")
    return payload, before


def qualification_identity(path: Path) -> dict[str, Any]:
    """Authenticate the checked qualified-input record by its exact bytes."""

    payload, _ = stable_file(
        path, maximum=MAX_QUALIFICATION_BYTES, label="qualification record"
    )
    try:
        value = json.loads(payload)
    except json.JSONDecodeError as error:
        raise ContractError("qualification record is invalid JSON") from error
    if not isinstance(value, dict) or value.get("qualification") != "qualified":
        raise ContractError("qualification record is not independently qualified")
    review = value.get("review")
    if not isinstance(review, dict) or set(review) != {"artifact_id", "reviewed_by"}:
        raise ContractError("qualification review provenance is incomplete")
    artifact_id = review.get("artifact_id")
    reviewed_by = review.get("reviewed_by")
    if (
        not isinstance(artifact_id, str)
        or re.fullmatch(r"[1-9][0-9]{0,19}", artifact_id) is None
        or not isinstance(reviewed_by, str)
        or not reviewed_by
    ):
        raise ContractError("qualification provenance is incomplete")
    return {
        "artifact_id": artifact_id,
        "bytes": len(payload),
        "reviewed_by": reviewed_by,
        "sha256": hashlib.sha256(payload).hexdigest(),
    }


def file_record(path: Path, name: str) -> dict[str, Any]:
    """Return one exact executable payload identity."""

    before = path.lstat()
    if (
        not stat.S_ISREG(before.st_mode)
        or before.st_nlink != 1
        or before.st_size < 1
        or before.st_size > MAX_BINARY_BYTES
    ):
        raise ContractError(f"{name} must be a bounded singly linked regular file")
    digest = hashlib.sha256()
    observed = 0
    with path.open("rb") as source:
        while True:
            chunk = source.read(1024 * 1024)
            if not chunk:
                break
            observed += len(chunk)
            if observed > MAX_BINARY_BYTES:
                raise ContractError(f"{name} exceeds its byte limit")
            digest.update(chunk)
    after = path.lstat()
    fields = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    if (
        observed != before.st_size
        or any(getattr(before, field) != getattr(after, field) for field in fields)
    ):
        raise ContractError(f"{name} changed while hashed")
    return {
        "bytes": observed,
        "path": name,
        "sha256": digest.hexdigest(),
    }


def expected_document(root: Path, source_commit: str, qualification: Path) -> dict[str, Any]:
    """Construct the complete closed artifact inventory."""

    return {
        "files": [file_record(root / name, name) for name in FILES],
        "qualification": qualification_identity(qualification),
        "schema_version": SCHEMA_VERSION,
        "source_commit": source_commit,
    }


def validate_root(root: Path, *, creating: bool) -> Path:
    """Resolve one canonical artifact root and reject unexpected entries."""

    absolute = root.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or not resolved.is_dir():
        raise ContractError("--root must be a canonical existing directory")
    expected = set(FILES)
    if not creating:
        expected.add(MANIFEST)
    observed = {entry.name for entry in os.scandir(resolved)}
    if observed != expected:
        raise ContractError("prebuilt artifact has missing or unexpected entries")
    return resolved


def create(root: Path, source_commit: str, qualification: Path) -> None:
    """Publish the canonical manifest without replacing any path."""

    resolved = validate_root(root, creating=True)
    manifest = resolved / MANIFEST
    document = expected_document(resolved, source_commit, qualification)
    payload = canonical_bytes(document)
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    flags |= getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(manifest, flags, 0o600)
    try:
        with os.fdopen(descriptor, "wb", closefd=True) as output:
            descriptor = -1
            output.write(payload)
            output.flush()
            os.fsync(output.fileno())
    finally:
        if descriptor >= 0:
            os.close(descriptor)
    verify(resolved, source_commit, qualification)


def verify(root: Path, source_commit: str, qualification: Path) -> None:
    """Require exact inventory, payload, source, and qualification identity."""

    resolved = validate_root(root, creating=False)
    payload, _ = stable_file(
        resolved / MANIFEST,
        maximum=MAX_QUALIFICATION_BYTES,
        label="prebuilt binary manifest",
    )
    expected = expected_document(resolved, source_commit, qualification)
    if payload != canonical_bytes(expected):
        raise ContractError("prebuilt binary manifest or payload identity differs")
    try:
        value = json.loads(payload)
    except json.JSONDecodeError as error:  # pragma: no cover - byte equality dominates
        raise ContractError("prebuilt binary manifest is invalid JSON") from error
    if (
        value.get("schema_version") != SCHEMA_VERSION
        or value.get("source_commit") != source_commit
        or any(SHA256.fullmatch(row["sha256"]) is None for row in value["files"])
    ):
        raise ContractError("prebuilt binary manifest contract is invalid")


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        if args.operation == "create":
            create(args.root, args.source_commit, args.qualification)
        else:
            verify(args.root, args.source_commit, args.qualification)
    except (OSError, ContractError) as error:
        print(f"check_prebuilt_binary_artifact: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
