#!/usr/bin/env python3
"""Fail-closed preflight for the authenticated Sumeragi formal PR lane.

The checked qualification is deliberately pending. This execution-free adapter
authenticates the excluded formal-workspace definition, its independent lock,
and the repository's immutable tool pins, writes bounded evidence, and returns
failure before resolving or starting Cargo, Java, TLAPS/TLC, Apalache, Verus,
or any network operation.  The separate formal-input qualifier can publish a
review candidate, and the execution-disabled external-Q handoff preparer can
authenticate it without changing this preflight's pending-only behavior.

TODO: Add a separately reviewed isolated executor that copies the exact commit
into a private read-only snapshot, materializes the qualified formal bundle,
and retains every identity through formal completion. Until that exists, a
``qualified`` record is unsupported here.
"""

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


SCHEMA_VERSION = 1
QUALIFICATION_PATH = "ci/sumeragi_formal_qualification.json"
QUALIFICATION_BLOCKER = (
    "reviewed immutable Sumeragi formal inputs and executor are unavailable"
)
MAX_SOURCE_BYTES = 32 * 1024 * 1024
MAX_QUALIFICATION_BYTES = 64 * 1024
SOURCE_PATHS = (
    "ci/check_sumeragi_formal.sh",
    "scripts/run_sumeragi_v2_formal_release.sh",
    "scripts/sumeragi_v2_release_process_policy.sh",
    "scripts/formal/run_sumeragi_v2_harness.sh",
    "scripts/formal/sumeragi_v2_harness.lock",
    "scripts/formal/install_sumeragi_v2_tlapm.sh",
    "scripts/formal/install_sumeragi_v2_tla2tools.sh",
    "scripts/formal/install_apalache.sh",
    "scripts/formal/install_sumeragi_v2_verus.sh",
    "scripts/formal/resolve_java.sh",
)
FORMAL_CARGO_MANIFEST = """[workspace]
members = ["crates/iroha_sumeragi_core"]
resolver = "2"

[workspace.package]
edition = "2024"
rust-version = "1.92"
version = "2.0.0-rc.2.0"
authors = ["Iroha 2 contributors"]
description = "Pure Sumeragi v2 verification workspace"
repository = "https://github.com/hyperledger-iroha/iroha"
documentation = "https://docs.iroha.tech"
homepage = "https://iroha.tech"
license = "Apache-2.0"
keywords = ["blockchain", "consensus"]
categories = ["algorithms"]

[workspace.lints.rust]
unsafe_code = "deny"
unexpected_cfgs = { level = "warn", check-cfg = ['cfg(verus_only)'] }
"""
FORMAL_MANIFEST_BYTES = FORMAL_CARGO_MANIFEST.encode("utf-8")
FORMAL_MANIFEST_SHA256 = hashlib.sha256(FORMAL_MANIFEST_BYTES).hexdigest()
HARNESS_LOCK_BYTES = 3655
HARNESS_LOCK_SHA256 = "9c49a60551d9f66c8786f2497cb107fb3214fb3420c4f5c23ba3d24814b3f97e"
TOOL_PINS: dict[str, dict[str, str | int]] = {
    "java": {"distribution": "temurin", "major": 17},
    "rust": {"release": "1.93.1"},
    "tlapm": {
        "archive_sha256": "a686da5dc31892edcd02f25bb14061427e29e16317002d43c5b5be970d1d5daf",
        "commit": "3ab43c7ff31db4ced850619d4746fa4c841a7681",
        "linux_asset_id": "482292328",
        "version": "1.6.0-pre",
    },
    "tla2tools": {
        "jar_sha256": "936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88",
        "version": "1.7.4",
    },
    "apalache": {
        "archive_sha256": "e0ebea7e45c8f99df8d92f2755101dda84ab71df06d1ec3a21955d3b53a886e2",
        "jar_sha256": "1ac65e9c16595c19241519b209c8055d1aa79bf718f23df7cde5cf9b3dd88f2a",
        "launcher_sha256": "bda52d2dbdbc7f6e95289a69dfe7ddeb162493ddd3501898d33ea7d1da3a8cd7",
        "version": "0.52.2",
    },
    "verus": {
        "archive_sha256": "d234121e38718860e00edaadd2807278f720f9715f8d6c90e22f5d606be92cf1",
        "platform": "x86-linux",
        "version": "0.2026.05.31.5dd6d83",
    },
}
PENDING_QUALIFICATION: dict[str, Any] = {
    "formal_workspace": {
        "cargo_manifest": {
            "bytes": len(FORMAL_MANIFEST_BYTES),
            "sha256": FORMAL_MANIFEST_SHA256,
        },
        "harness_lock": {
            "bytes": HARNESS_LOCK_BYTES,
            "sha256": HARNESS_LOCK_SHA256,
        },
    },
    "formal_tools": {
        "payload_tree": {"bytes": None, "files": None, "sha256": None},
        "requirements": TOOL_PINS,
    },
    "input_bundle": {"artifact_id": None, "bytes": None, "sha256": None},
    "qualification": "pending",
    "reason": (
        "Pending an independently reviewed immutable formal-input bundle and "
        "authenticated executor; no formal tool or Cargo workload may start."
    ),
    "required_source_commit": None,
    "reviewed_by": None,
    "schema_version": 1,
    "workspace_source_manifest_sha256": None,
}


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument(
        "--qualification",
        type=Path,
        default=Path(QUALIFICATION_PATH),
    )
    parser.add_argument("--expected-source-commit", required=True)
    parser.add_argument("--json-out", type=Path)
    return parser


def _canonical_root(path: Path) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or absolute.is_symlink() or not absolute.is_dir():
        raise ValueError("--root must be a canonical non-symlink directory")
    if resolved == Path(resolved.anchor):
        raise ValueError("--root must not be a filesystem root")
    return resolved


def _read_regular(path: Path, maximum: int) -> bytes:
    """Read one bounded, singly linked regular file through one held FD."""

    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    try:
        before = os.fstat(descriptor)
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or before.st_size <= 0
            or before.st_size > maximum
        ):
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
    identity = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_uid",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    if tuple(getattr(before, field) for field in identity) != tuple(
        getattr(after, field) for field in identity
    ):
        raise ValueError(f"input changed while read: {path}")
    named = os.stat(path, follow_symlinks=False)
    if tuple(getattr(after, field) for field in identity) != tuple(
        getattr(named, field) for field in identity
    ):
        raise ValueError(f"input path changed identity while read: {path}")
    if len(payload) != before.st_size or len(payload) > maximum:
        raise ValueError(f"input length changed or exceeded its bound: {path}")
    return bytes(payload)


def _strict_json(payload: bytes, path: Path) -> dict[str, Any]:
    def reject_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f"duplicate JSON field in {path}: {key}")
            result[key] = value
        return result

    def reject_constant(value: str) -> None:
        raise ValueError(f"non-finite JSON value in {path}: {value}")

    try:
        value = json.loads(
            payload.decode("utf-8", errors="strict"),
            object_pairs_hook=reject_pairs,
            parse_constant=reject_constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"qualification is not strict JSON: {error}") from error
    if not isinstance(value, dict):
        raise ValueError("qualification must be a JSON object")
    return value


def load_pending_qualification(path: Path) -> dict[str, Any]:
    """Accept only the exact checked pending record; no qualified path exists."""

    payload = _strict_json(_read_regular(path, MAX_QUALIFICATION_BYTES), path)
    if payload != PENDING_QUALIFICATION:
        if payload.get("qualification") == "qualified":
            raise ValueError(
                "qualified formal inputs are unsupported until the authenticated "
                "exact-source formal executor is reviewed"
            )
        raise ValueError("formal qualification must match the exact pending record")
    return payload


def _require_once(text: str, fragment: str, context: str) -> None:
    count = text.count(fragment)
    if count != 1:
        raise ValueError(f"{context} must contain exactly one {fragment!r}; found {count}")


def inspect_contract(root: Path) -> tuple[dict[str, str], dict[str, Any]]:
    """Authenticate the source-side formal workspace and immutable pin contract."""

    payloads: dict[str, bytes] = {}
    texts: dict[str, str] = {}
    digests: dict[str, str] = {}
    for relative in SOURCE_PATHS:
        payload = _read_regular(root / relative, MAX_SOURCE_BYTES)
        payloads[relative] = payload
        digests[relative] = hashlib.sha256(payload).hexdigest()
        try:
            texts[relative] = payload.decode("utf-8", errors="strict")
        except UnicodeDecodeError as error:
            raise ValueError(f"formal contract source is not UTF-8: {relative}") from error

    lock = payloads["scripts/formal/sumeragi_v2_harness.lock"]
    if (
        len(lock) != HARNESS_LOCK_BYTES
        or hashlib.sha256(lock).hexdigest() != HARNESS_LOCK_SHA256
    ):
        raise ValueError("formal harness lock differs from its reviewed source contract")

    harness = texts["scripts/formal/run_sumeragi_v2_harness.sh"]
    manifest_marker = (
        'cat >"$verify_workspace/Cargo.toml" <<\'EOF\'\n'
        + FORMAL_CARGO_MANIFEST
        + "EOF\n"
    )
    _require_once(harness, manifest_marker, "formal harness")
    _require_once(
        harness,
        'readonly PRODUCTION_CORE_DIR="${REPO_ROOT}/crates/iroha_core/src/sumeragi/v2_core"',
        "formal harness",
    )
    _require_once(
        harness,
        '  "$REPO_ROOT/crates/iroha_sumeragi_core" \\\n'
        '  "$verify_workspace/crates/iroha_sumeragi_core"',
        "formal harness",
    )
    _require_once(
        harness,
        '  "$PRODUCTION_CORE_DIR" \\\n'
        '  "$verify_workspace/crates/iroha_core/src/sumeragi/v2_core"',
        "formal harness",
    )
    _require_once(
        harness,
        f'readonly HARNESS_LOCK_SHA256="{HARNESS_LOCK_SHA256}"',
        "formal harness",
    )
    _require_once(harness, 'cp -- "$HARNESS_LOCK" Cargo.lock', "formal harness")
    if harness.count("run_cargo test --locked --offline") != 11:
        raise ValueError(
            "formal harness must retain exactly eleven locked/offline Cargo tests"
        )

    release = texts["scripts/run_sumeragi_v2_formal_release.sh"]
    _require_once(
        release, "bash ci/check_sumeragi_formal.sh", "formal release wrapper"
    )
    _require_once(
        release,
        'readonly source_harness_lock="scripts/formal/sumeragi_v2_harness.lock"',
        "formal release wrapper",
    )
    _require_once(release, 'tlaps_threads 1 \\\n', "formal release wrapper")

    gate = texts["ci/check_sumeragi_formal.sh"]
    for fragment in (
        "scripts/formal/run_sumeragi_v2_tlaps.sh",
        "scripts/formal/run_sumeragi_v2_tlc.sh ci",
        "scripts/verify_sumeragi_v2.sh",
        "scripts/formal/sumeragi_v2_verus_evidence.py validate",
    ):
        _require_once(gate, fragment, "formal gate")

    pin_fragments = {
        "scripts/formal/install_sumeragi_v2_tlapm.sh": (
            'readonly TLAPM_VERSION="1.6.0-pre"',
            'readonly TLAPM_COMMIT="3ab43c7ff31db4ced850619d4746fa4c841a7681"',
            'readonly RELEASE_ASSET_ID="482292328"',
            'readonly ARCHIVE_SHA256="a686da5dc31892edcd02f25bb14061427e29e16317002d43c5b5be970d1d5daf"',
        ),
        "scripts/formal/install_sumeragi_v2_tla2tools.sh": (
            'readonly VERSION="1.7.4"',
            'readonly JAR_SHA256="936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88"',
        ),
        "scripts/formal/install_apalache.sh": (
            'readonly pinned_version="0.52.2"',
            'readonly pinned_archive_sha256="e0ebea7e45c8f99df8d92f2755101dda84ab71df06d1ec3a21955d3b53a886e2"',
            'readonly pinned_launcher_sha256="bda52d2dbdbc7f6e95289a69dfe7ddeb162493ddd3501898d33ea7d1da3a8cd7"',
            'readonly pinned_jar_sha256="1ac65e9c16595c19241519b209c8055d1aa79bf718f23df7cde5cf9b3dd88f2a"',
        ),
        "scripts/formal/install_sumeragi_v2_verus.sh": (
            'readonly VERSION="0.2026.05.31.5dd6d83"',
            'readonly PLATFORM="x86-linux"',
            'readonly ARCHIVE_SHA256="d234121e38718860e00edaadd2807278f720f9715f8d6c90e22f5d606be92cf1"',
        ),
    }
    for relative, fragments in pin_fragments.items():
        for fragment in fragments:
            _require_once(texts[relative], fragment, relative)
    resolver = texts["scripts/formal/resolve_java.sh"]
    _require_once(resolver, "for version in 21 17; do", "Java resolver")

    workspace = {
        "cargo_manifest": {
            "bytes": len(FORMAL_MANIFEST_BYTES),
            "sha256": FORMAL_MANIFEST_SHA256,
        },
        "harness_lock": {
            "bytes": len(lock),
            "sha256": hashlib.sha256(lock).hexdigest(),
        },
    }
    return dict(sorted(digests.items())), workspace


def _report(
    expected_source_commit: str,
    qualification: dict[str, Any],
    digests: dict[str, str],
    workspace: dict[str, Any],
) -> dict[str, Any]:
    return {
        "blockers": [QUALIFICATION_BLOCKER],
        "expected_source_commit": expected_source_commit,
        **_execution_flags(),
        "required_formal_tool_contract": qualification["formal_tools"][
            "requirements"
        ],
        "formal_workspace": workspace,
        "qualification": qualification["qualification"],
        "schema_version": SCHEMA_VERSION,
        "source_sha256": digests,
        "status": "blocked",
    }


def _execution_flags() -> dict[str, bool]:
    """Return the complete execution-free flag set for every report state."""

    return {
        "cargo_started": False,
        "formal_started": False,
        "java_started": False,
        "network_started": False,
        "rustc_started": False,
        "tools_resolved": False,
        "workload_started": False,
    }


def _invalid_report(expected_source_commit: str, error: str) -> dict[str, Any]:
    """Return strict evidence that validation failed before any execution."""

    return {
        "blockers": [error],
        "expected_source_commit": expected_source_commit,
        **_execution_flags(),
        "qualification": "invalid",
        "schema_version": SCHEMA_VERSION,
        "status": "invalid",
    }


def _write_report(path: Path, root: Path, report: dict[str, Any]) -> None:
    """Publish one no-clobber report outside the source workspace."""

    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    destination = parent / absolute.name
    if not absolute.name or absolute.name in {".", ".."}:
        raise ValueError("--json-out must name one file in an existing directory")
    if os.path.commonpath((str(destination), str(root))) == str(root):
        raise ValueError("--json-out must be external to the source workspace")
    if os.path.lexists(destination):
        raise ValueError("--json-out must not replace an existing path")
    temporary = parent / f".{absolute.name}.tmp.{os.getpid()}"
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    descriptor = os.open(temporary, flags, 0o600)
    try:
        payload = (
            json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n"
        ).encode("utf-8")
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise OSError("formal evidence write did not make progress")
            view = view[written:]
        os.fsync(descriptor)
    except BaseException:
        try:
            os.unlink(temporary)
        except OSError:
            pass
        raise
    finally:
        os.close(descriptor)
    try:
        os.link(temporary, destination, follow_symlinks=False)
        os.unlink(temporary)
    except BaseException:
        try:
            os.unlink(temporary)
        except OSError:
            pass
        raise


def run(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    root: Path | None = None
    try:
        root = _canonical_root(args.root)
        if re.fullmatch(r"[0-9a-f]{40}", args.expected_source_commit) is None:
            raise ValueError(
                "--expected-source-commit must be a lowercase 40-character commit"
            )
        qualification_path = args.qualification
        if not qualification_path.is_absolute():
            qualification_path = root / qualification_path
        qualification = load_pending_qualification(qualification_path)
        digests, workspace = inspect_contract(root)
        report = _report(
            args.expected_source_commit, qualification, digests, workspace
        )
        if args.json_out is None:
            print(
                json.dumps(
                    report,
                    sort_keys=True,
                    separators=(",", ":"),
                    allow_nan=False,
                )
            )
        else:
            _write_report(args.json_out, root, report)
        print(
            f"authenticated Sumeragi formal gate blocked: {QUALIFICATION_BLOCKER}",
            file=sys.stderr,
        )
        return 1
    except (OSError, ValueError) as error:
        if (
            args.json_out is not None
            and root is not None
            and not os.path.lexists(args.json_out)
        ):
            try:
                _write_report(
                    args.json_out,
                    root,
                    _invalid_report(args.expected_source_commit, str(error)),
                )
            except (OSError, ValueError):
                pass
        print(
            f"authenticated Sumeragi formal contract is invalid: {error}",
            file=sys.stderr,
        )
        return 2


if __name__ == "__main__":
    raise SystemExit(run())
