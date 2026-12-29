#!/usr/bin/env python3
"""Execution-free pending preflight for the two Nexus PR proof suites.

TODO: Add independently reviewed disposable exact-source executors for the
qualified suite-specific immutable inputs. Until an executor is reviewed, this
adapter rejects ``qualified`` and starts no child.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import secrets
import stat
import sys
from pathlib import Path, PurePosixPath
from typing import Any, Sequence


SCHEMA_VERSION = 2
QUALIFICATION_PATH = "ci/nexus_pr_qualification.json"
BLOCKER = (
    "qualified immutable offline inputs and a reviewed disposable exact-source "
    "Nexus executor are unavailable"
)
MAX_FILE_BYTES = 4 * 1024 * 1024
MAX_RECORD_BYTES = 128 * 1024
STABLE_STAT_FIELDS = (
    "st_dev",
    "st_ino",
    "st_mode",
    "st_nlink",
    "st_uid",
    "st_size",
    "st_mtime_ns",
    "st_ctime_ns",
)
SUITES = ("cross-dataspace", "cross-lane")
REQUIRED_RUST_RELEASE = "1.93.1"
REQUIRED_HOST = "x86_64-unknown-linux-gnu"
BUNDLE_NAMES = {
    "cross-dataspace": "iroha-nexus-cross-dataspace-inputs-v1.zip",
    "cross-lane": "iroha-nexus-cross-lane-inputs-v1.zip",
}
TOOL_PATHS = {
    name: f"toolchain/bin/{name}" for name in ("cargo", "rustc", "rustdoc")
}
CONTRACTS: dict[str, dict[str, Any]] = {
    "cross-dataspace": {
        "expected_runs": 10,
        "filter": "nexus::cross_dataspace_localnet::cross_dataspace_atomic_swap_is_all_or_nothing",
        "profile": "release",
        "retries": 0,
        "target": "nexus_and_streaming",
    },
    "cross-lane": {
        "filters": [
            "batch_verification_",
            "get_sumeragi_status_rejects_",
            "get_cross_lane_transfer_proofs_",
            "sumeragi_status_json_endpoint_decodes_to_wire_end_to_end",
        ],
        "network_required": True,
        "profile": "release",
        "test_threads": 1,
    },
}


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=SUITES, required=True)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--qualification", type=Path, default=Path(QUALIFICATION_PATH))
    parser.add_argument("--expected-source-commit", required=True)
    parser.add_argument("--json-out", type=Path)
    return parser


def _read_regular(path: Path, maximum: int) -> bytes:
    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    try:
        before = os.fstat(descriptor)
        if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1 or not 0 < before.st_size <= maximum:
            raise ValueError(f"input must be a bounded singly linked regular file: {path}")
        payload = bytearray()
        while len(payload) <= maximum:
            chunk = os.read(descriptor, min(1024 * 1024, maximum + 1 - len(payload)))
            if not chunk:
                break
            payload.extend(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    identity = tuple(getattr(before, field) for field in STABLE_STAT_FIELDS)
    if identity != tuple(getattr(after, field) for field in STABLE_STAT_FIELDS):
        raise ValueError(f"input changed while read: {path}")
    named = os.stat(path, follow_symlinks=False)
    if identity != tuple(
        getattr(named, field) for field in STABLE_STAT_FIELDS
    ):
        raise ValueError(f"input path changed identity while read: {path}")
    if len(payload) != before.st_size or len(payload) > maximum:
        raise ValueError(f"input length changed or exceeded its bound: {path}")
    return bytes(payload)


def _strict_json(path: Path) -> dict[str, Any]:
    def pairs(rows: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, value in rows:
            if key in result:
                raise ValueError(f"duplicate JSON field: {key}")
            result[key] = value
        return result

    def constant(value: str) -> None:
        raise ValueError(f"non-finite JSON value: {value}")

    try:
        value = json.loads(
            _read_regular(path, MAX_RECORD_BYTES).decode("utf-8", errors="strict"),
            object_pairs_hook=pairs,
            parse_constant=constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"qualification is not strict JSON: {error}") from error
    if not isinstance(value, dict):
        raise ValueError("qualification must be a JSON object")
    return value


def _canonical_root(path: Path) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or absolute.is_symlink() or not absolute.is_dir():
        raise ValueError("--root must be a canonical non-symlink directory")
    return resolved


def _root_identity(path: Path) -> tuple[int, int]:
    metadata = os.stat(path, follow_symlinks=False)
    return metadata.st_dev, metadata.st_ino


def load_pending(path: Path) -> dict[str, Any]:
    record = _strict_json(path)
    if record.get("qualification") == "qualified":
        raise ValueError("qualified Nexus inputs are unsupported until executor review")
    if set(record) != {"qualification", "reason", "schema_version", "suites"}:
        raise ValueError("Nexus qualification has ambiguous fields")
    if record["schema_version"] != SCHEMA_VERSION or record["qualification"] != "pending":
        raise ValueError("Nexus qualification must be schema-v2 pending")
    if not isinstance(record["reason"], str) or not record["reason"]:
        raise ValueError("Nexus pending review fields are invalid")
    suites = record["suites"]
    if not isinstance(suites, dict) or set(suites) != set(SUITES):
        raise ValueError("Nexus qualification must contain exactly both suites")
    for suite, item in suites.items():
        if not isinstance(item, dict) or set(item) != {
            "cargo_cache",
            "cargo_lock",
            "contract",
            "input_bundle",
            "required_source_commit",
            "reviewed_by",
            "source_files",
            "toolchain",
            "workspace_source_manifest_sha256",
        }:
            raise ValueError(f"{suite} qualification has ambiguous fields")
        if (
            item["required_source_commit"] is not None
            or item["reviewed_by"] is not None
            or item["workspace_source_manifest_sha256"] is not None
        ):
            raise ValueError(f"{suite} pending source identities must be null")
        if item["input_bundle"] != {
            "artifact_id": None,
            "bytes": None,
            "name": BUNDLE_NAMES[suite],
            "sha256": None,
        }:
            raise ValueError(f"{suite} pending bundle identities must be null")
        if item["cargo_lock"] != {"bytes": None, "sha256": None}:
            raise ValueError(f"{suite} pending Cargo lock identity must be null")
        if item["cargo_cache"] != {
            "tree": {
                "bytes": None,
                "files": None,
                "records": None,
                "sha256": None,
            }
        }:
            raise ValueError(f"{suite} pending Cargo cache identity must be null")
        expected_tools = {
            name: {
                "bytes": None,
                "relative_path": relative,
                "sha256": None,
            }
            for name, relative in TOOL_PATHS.items()
        }
        if item["toolchain"] != {
            "host": REQUIRED_HOST,
            "release": REQUIRED_RUST_RELEASE,
            "root": "toolchain",
            "tools": expected_tools,
            "tree": {
                "bytes": None,
                "files": None,
                "records": None,
                "sha256": None,
            },
        }:
            raise ValueError(f"{suite} pending toolchain identity differs")
        if json.dumps(
            item["contract"], sort_keys=True, separators=(",", ":")
        ) != json.dumps(
            CONTRACTS[suite], sort_keys=True, separators=(",", ":")
        ):
            raise ValueError(f"{suite} suite contract differs")
        sources = item["source_files"]
        if not isinstance(sources, dict) or not sources:
            raise ValueError(f"{suite} source inventory is empty")
        for relative, identity in sources.items():
            if not isinstance(relative, str):
                raise ValueError(f"{suite} source path is unsafe")
            pure = PurePosixPath(relative)
            if (
                not relative
                or "\\" in relative
                or pure.is_absolute()
                or pure.as_posix() != relative
                or any(part in {"", ".", ".."} for part in pure.parts)
            ):
                raise ValueError(f"{suite} source path is unsafe")
            if not isinstance(identity, dict) or set(identity) != {"bytes", "sha256"}:
                raise ValueError(f"{suite} source identity is ambiguous")
            if type(identity["bytes"]) is not int or not 0 < identity["bytes"] <= MAX_FILE_BYTES:
                raise ValueError(f"{suite} source byte length is invalid")
            if not isinstance(identity["sha256"], str) or re.fullmatch(r"[0-9a-f]{64}", identity["sha256"]) is None:
                raise ValueError(f"{suite} source digest is invalid")
    return record


def inspect_suite(root: Path, item: dict[str, Any], suite: str) -> dict[str, dict[str, Any]]:
    observed: dict[str, dict[str, Any]] = {}
    for relative, expected in sorted(item["source_files"].items()):
        path = root.joinpath(*PurePosixPath(relative).parts)
        if path.absolute() != path.resolve(strict=True):
            raise ValueError(f"{suite} source path traverses a link: {relative}")
        payload = _read_regular(path, MAX_FILE_BYTES)
        identity = {"bytes": len(payload), "sha256": hashlib.sha256(payload).hexdigest()}
        if identity != expected:
            raise ValueError(f"{suite} source authentication failed: {relative}")
        observed[relative] = identity
    return observed


def _write_report(path: Path, root: Path, report: dict[str, Any]) -> None:
    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    destination = parent / absolute.name
    if not absolute.name or absolute.name in {".", ".."}:
        raise ValueError("--json-out must name one file")
    if os.path.commonpath((str(destination), str(root))) == str(root):
        raise ValueError("--json-out must be external to the source workspace")
    if os.path.lexists(destination):
        raise ValueError("--json-out must not replace an existing path")
    temporary = parent / (
        f".{absolute.name}.tmp.{os.getpid()}.{secrets.token_hex(16)}"
    )
    flags = os.O_RDWR | os.O_CREAT | os.O_EXCL
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(temporary, flags, 0o600)
    published_inode: tuple[int, int] | None = None
    opening = os.fstat(descriptor)
    temporary_inode: tuple[int, int] | None = (
        opening.st_dev,
        opening.st_ino,
    )
    try:
        payload = (json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n").encode()
        if not 0 < len(payload) <= MAX_RECORD_BYTES:
            raise ValueError("evidence report exceeds its byte limit")
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise OSError("evidence write did not make progress")
            view = view[written:]
        os.fsync(descriptor)
        before = os.fstat(descriptor)
        before_identity = tuple(
            getattr(before, field) for field in STABLE_STAT_FIELDS
        )
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or before.st_size != len(payload)
            or (before.st_dev, before.st_ino) != temporary_inode
            or tuple(
                getattr(
                    os.stat(temporary, follow_symlinks=False), field
                )
                for field in STABLE_STAT_FIELDS
            )
            != before_identity
        ):
            raise ValueError("evidence temporary changed while written")
        os.link(temporary, destination, follow_symlinks=False)
        published = os.stat(destination, follow_symlinks=False)
        published_inode = (published.st_dev, published.st_ino)
        if published_inode != temporary_inode:
            raise ValueError("evidence publication linked a replacement")
        os.lseek(descriptor, 0, os.SEEK_SET)
        observed = bytearray()
        after_link = os.fstat(descriptor)
        after_link_identity = tuple(
            getattr(after_link, field) for field in STABLE_STAT_FIELDS
        )
        while len(observed) <= MAX_RECORD_BYTES:
            chunk = os.read(
                descriptor,
                min(1024 * 1024, MAX_RECORD_BYTES + 1 - len(observed)),
            )
            if not chunk:
                break
            observed.extend(chunk)
        named_temporary = os.stat(temporary, follow_symlinks=False)
        named_destination = os.stat(destination, follow_symlinks=False)
        closing = os.fstat(descriptor)
        if (
            bytes(observed) != payload
            or closing.st_nlink != 2
            or tuple(
                getattr(closing, field) for field in STABLE_STAT_FIELDS
            )
            != after_link_identity
            or (named_temporary.st_dev, named_temporary.st_ino)
            != temporary_inode
            or (named_destination.st_dev, named_destination.st_ino)
            != temporary_inode
        ):
            raise ValueError("published evidence identity or bytes differ")
        directory = os.open(
            parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
        )
        try:
            os.fsync(directory)
            temporary.unlink()
            final = os.stat(destination, follow_symlinks=False)
            if (
                (final.st_dev, final.st_ino) != temporary_inode
                or os.fstat(descriptor).st_nlink != 1
            ):
                raise ValueError("published evidence changed while finalized")
            os.fsync(directory)
        finally:
            os.close(directory)
    except BaseException:
        if published_inode is not None:
            try:
                current = os.stat(destination, follow_symlinks=False)
                if (current.st_dev, current.st_ino) == published_inode:
                    destination.unlink()
            except FileNotFoundError:
                pass
        raise
    finally:
        os.close(descriptor)
        if temporary_inode is not None:
            try:
                current = os.stat(temporary, follow_symlinks=False)
                if (current.st_dev, current.st_ino) == temporary_inode:
                    temporary.unlink()
            except FileNotFoundError:
                pass


def _flags() -> dict[str, bool]:
    return {
        "cargo_started": False,
        "network_started": False,
        "test_started": False,
        "tools_resolved": False,
        "workload_started": False,
    }


def _invalid_report(
    suite: str, expected_source_commit: str, error: str
) -> dict[str, Any]:
    """Return bounded fail-closed evidence for one invalid preflight."""

    return {
        "blockers": [error[:1024]],
        "expected_source_commit": expected_source_commit,
        **_flags(),
        "qualification": "invalid",
        "schema_version": SCHEMA_VERSION,
        "status": "invalid",
        "suite": suite,
        "valid": False,
    }


def run(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    root: Path | None = None
    try:
        root = _canonical_root(args.root)
        root_identity = _root_identity(root)
        if re.fullmatch(r"[0-9a-f]{40}", args.expected_source_commit) is None:
            raise ValueError("--expected-source-commit must be a lowercase 40-character commit")
        qualification = args.qualification if args.qualification.is_absolute() else root / args.qualification
        record = load_pending(qualification)
        item = record["suites"][args.suite]
        observed = inspect_suite(root, item, args.suite)
        if _root_identity(root) != root_identity:
            raise ValueError("source root changed while Nexus inputs were inspected")
        report = {
            "blockers": [BLOCKER],
            "contract": item["contract"],
            "expected_source_commit": args.expected_source_commit,
            **_flags(),
            "qualification": "pending",
            "schema_version": SCHEMA_VERSION,
            "source_files": observed,
            "status": "blocked",
            "suite": args.suite,
            "valid": False,
        }
        if args.json_out is None:
            print(json.dumps(report, sort_keys=True, separators=(",", ":"), allow_nan=False))
        else:
            _write_report(args.json_out, root, report)
        print(f"authenticated Nexus {args.suite} gate blocked: {BLOCKER}", file=sys.stderr)
        return 1
    except (OSError, ValueError) as error:
        if args.json_out is not None and root is not None:
            try:
                _write_report(
                    args.json_out,
                    root,
                    _invalid_report(
                        args.suite,
                        args.expected_source_commit,
                        str(error),
                    ),
                )
            except (OSError, ValueError):
                pass
        print(f"authenticated Nexus contract is invalid: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(run())
