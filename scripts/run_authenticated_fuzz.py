#!/usr/bin/env python3
"""Fail-closed preflight for the authenticated nightly fuzz release lane.

The checked qualification is deliberately pending. This execution-free
adapter authenticates the source-side Norito/IVM fuzz inventory, records the
complete future offline-execution contract, writes bounded evidence, and
returns failure before artifact lookup or resolving/starting Cargo, rustc,
rustup, cargo-fuzz, a fuzz target, or any network operation.

The deterministic packer, downloaded-artifact qualifier, and execution-disabled
external-Q handoff preparer are implemented. TODO: Add the separately reviewed
isolated executor for this reserved schema. The executor must retain all
extraction, source-snapshot, tool-tree, target-lease, and transcript identities
through every target. Until that review exists, a ``qualified`` record is
unsupported and cannot make this module execute a workload.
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
QUALIFICATION_PATH = "ci/authenticated_fuzz_inputs.json"
QUALIFICATION_BLOCKER = (
    "reviewed immutable nightly fuzz inputs and executor are unavailable"
)
MAX_SOURCE_BYTES = 32 * 1024 * 1024
MAX_QUALIFICATION_BYTES = 128 * 1024
PINNED_NIGHTLY = "nightly-2025-05-08"
PINNED_HOST = "x86_64-unknown-linux-gnu"
PINNED_CARGO_FUZZ = "0.13.2"
NORITO_TARGETS = (
    "json_parse_string",
    "json_parse_string_ref",
    "json_skip_value",
    "json_from_json_equiv",
    "aos_view_optstr_equiv",
    "aos_view_optu32_equiv",
    "aos_view_enum_equiv",
    "aos_ncb_equiv_str_u32",
    "aos_ncb_equiv_bytes_u32",
)
IVM_TARGETS = ("tlv_validate", "kotodama_lower", "numeric_v1")
MANIFEST_CONTRACT = {
    "norito": {
        "bytes": 1436,
        "path": "crates/norito/fuzz/Cargo.toml",
        "sha256": "b0f3f178c0112ec78073cc439576ba14873b349b7328ba7ea66be564458814a7",
    },
    "ivm": {
        "bytes": 699,
        "path": "crates/ivm/fuzz/Cargo.toml",
        "sha256": "071a3bb9eb6ca307b1ec84963a3eadc80dd5aba9791944024753e938b5953e34",
    },
}
SOURCE_PATHS = (
    "scripts/fuzz_smoke.sh",
    MANIFEST_CONTRACT["norito"]["path"],
    MANIFEST_CONTRACT["ivm"]["path"],
    *(f"crates/norito/fuzz/fuzz_targets/{target}.rs" for target in NORITO_TARGETS),
    *(f"crates/ivm/fuzz/fuzz_targets/{target}.rs" for target in IVM_TARGETS),
)


def _empty_file_identity(relative_path: str) -> dict[str, Any]:
    return {"bytes": None, "relative_path": relative_path, "sha256": None}


def _empty_tree_identity() -> dict[str, None]:
    return {"bytes": None, "files": None, "records": None, "sha256": None}


EXECUTION_CONTRACT: dict[str, Any] = {
    "cargo": {
        "install_allowed": False,
        "lock_policy": "materialize-both-authenticated-v4-locks-and-check-unchanged",
        "net_offline": True,
    },
    "checkpoints": {
        "extracted_input": ["after-extraction", "after-each-target", "after-workload"],
        "source_snapshot": ["after-copy", "before-each-target", "after-each-target"],
        "target_lease": ["before-each-target", "after-each-target", "after-workload"],
        "tool_payload": ["after-extraction", "before-each-target", "after-each-target"],
        "transcript": ["exclusive-create", "stable-read-after-target", "final-hash"],
    },
    "limits": {
        "codegen_units": 16,
        "max_total_time_seconds": 60,
        "rss_limit_mb": 3072,
        "runs": 10000,
    },
    "network_allowed_after_qualification": False,
    "source": {
        "exact_commit_required": True,
        "private_snapshot_required": True,
        "read_only_except_fuzz_outputs": True,
        "tracked_and_untracked_clean_required": True,
    },
    "targets": {"ivm": list(IVM_TARGETS), "norito": list(NORITO_TARGETS)},
    "transcript": {
        "bounded": True,
        "per_target": True,
        "stable_identity_required": True,
    },
}

PENDING_QUALIFICATION: dict[str, Any] = {
    "artifact_repository": "hyperledger/iroha",
    "cargo_cache": {"normalized_tree": _empty_tree_identity()},
    "cargo_fuzz": {
        **_empty_file_identity("tools/cargo-fuzz"),
        "version": PINNED_CARGO_FUZZ,
    },
    "execution_contract": EXECUTION_CONTRACT,
    "fuzz_workspaces": {
        "ivm": {
            "lock": _empty_file_identity("locks/ivm/Cargo.lock"),
            "manifest": MANIFEST_CONTRACT["ivm"],
        },
        "norito": {
            "lock": _empty_file_identity("locks/norito/Cargo.lock"),
            "manifest": MANIFEST_CONTRACT["norito"],
        },
    },
    "host_triple": PINNED_HOST,
    "input_bundle": {
        "artifact_id": None,
        "bytes": None,
        "format": "deterministic-zip-v1",
        "sha256": None,
    },
    "nightly_toolchain": {
        "cargo": _empty_file_identity(
            f"rustup-home/toolchains/{PINNED_NIGHTLY}-{PINNED_HOST}/bin/cargo"
        ),
        "name": PINNED_NIGHTLY,
        "rustc": _empty_file_identity(
            f"rustup-home/toolchains/{PINNED_NIGHTLY}-{PINNED_HOST}/bin/rustc"
        ),
        "rustdoc": _empty_file_identity(
            f"rustup-home/toolchains/{PINNED_NIGHTLY}-{PINNED_HOST}/bin/rustdoc"
        ),
        "tree": _empty_tree_identity(),
    },
    "qualification": "pending",
    "reason": (
        "Pending an independently reviewed immutable nightly fuzz bundle, "
        "downloaded-artifact qualification, and authenticated offline executor; "
        "no artifact lookup, Rust tool, or fuzz workload may start."
    ),
    "required_source_commit": None,
    "reviewed_by": None,
    "rustup": _empty_file_identity("tools/rustup"),
    "schema_version": SCHEMA_VERSION,
    "workspace_source_manifest_sha256": None,
}


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--qualification", type=Path, default=Path(QUALIFICATION_PATH))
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
    identity_fields = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_uid",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    if tuple(getattr(before, field) for field in identity_fields) != tuple(
        getattr(after, field) for field in identity_fields
    ):
        raise ValueError(f"input changed while read: {path}")
    named = os.stat(path, follow_symlinks=False)
    if tuple(getattr(after, field) for field in identity_fields) != tuple(
        getattr(named, field) for field in identity_fields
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


def _json_equal(left: Any, right: Any) -> bool:
    """Compare JSON values without Python's bool/int equality aliases."""

    try:
        return json.dumps(
            left, sort_keys=True, separators=(",", ":"), allow_nan=False
        ) == json.dumps(
            right, sort_keys=True, separators=(",", ":"), allow_nan=False
        )
    except (RecursionError, TypeError, ValueError) as error:
        raise ValueError("fuzz qualification is not canonicalizable") from error


def load_pending_qualification(path: Path) -> dict[str, Any]:
    """Accept only the exact checked pending record; no qualified path exists."""

    payload = _strict_json(_read_regular(path, MAX_QUALIFICATION_BYTES), path)
    if not _json_equal(payload, PENDING_QUALIFICATION):
        if payload.get("qualification") == "qualified":
            raise ValueError(
                "qualified nightly fuzz inputs are unsupported until the "
                "downloaded-artifact qualifier and offline executor are reviewed"
            )
        raise ValueError("fuzz qualification must match the exact pending record")
    return payload


def _require_once(text: str, fragment: str, context: str) -> None:
    count = text.count(fragment)
    if count != 1:
        raise ValueError(f"{context} must contain exactly one {fragment!r}; found {count}")


def _manifest_bins(text: str, context: str) -> tuple[tuple[str, str], ...]:
    rows: list[tuple[str, str]] = []
    current: dict[str, str] | None = None
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if line == "[[bin]]":
            if current is not None:
                if set(current) != {"name", "path"}:
                    raise ValueError(f"{context} has an incomplete fuzz binary")
                rows.append((current["name"], current["path"]))
            current = {}
            continue
        if line.startswith("["):
            if current is not None:
                if set(current) != {"name", "path"}:
                    raise ValueError(f"{context} has an incomplete fuzz binary")
                rows.append((current["name"], current["path"]))
                current = None
            continue
        if current is None or "=" not in line:
            continue
        key, value = (part.strip() for part in line.split("=", 1))
        if key in {"name", "path"} and value.startswith('"') and value.endswith('"'):
            if key in current:
                raise ValueError(f"{context} repeats fuzz binary field {key}")
            current[key] = value[1:-1]
    if current is not None:
        if set(current) != {"name", "path"}:
            raise ValueError(f"{context} has an incomplete fuzz binary")
        rows.append((current["name"], current["path"]))
    return tuple(rows)


def inspect_contract(root: Path) -> tuple[dict[str, str], dict[str, Any]]:
    """Authenticate the source-side fuzz definitions without resolving tools."""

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
            raise ValueError(f"fuzz contract source is not UTF-8: {relative}") from error

    manifests: dict[str, dict[str, Any]] = {}
    expected_targets = {"norito": NORITO_TARGETS, "ivm": IVM_TARGETS}
    expected_dependencies = {
        "norito": (
            'libfuzzer-sys = { version = "0.4.10", features = ["arbitrary-derive"] }',
            'arbitrary = { version = "1.4.2", features = ["derive"] }',
            'norito = {path = ".."}',
        ),
        "ivm": (
            'libfuzzer-sys = { version = "0.4.10", features = ["arbitrary-derive"] }',
            'arbitrary = { version = "1.4.2", features = ["derive"] }',
            'ivm = { path = ".." }',
            'iroha_primitives = { path = "../../iroha_primitives" }',
        ),
    }
    for family in ("norito", "ivm"):
        contract = MANIFEST_CONTRACT[family]
        relative = str(contract["path"])
        payload = payloads[relative]
        digest = hashlib.sha256(payload).hexdigest()
        if len(payload) != contract["bytes"] or digest != contract["sha256"]:
            raise ValueError(f"{family} fuzz manifest differs from its reviewed source contract")
        text = texts[relative]
        for dependency in expected_dependencies[family]:
            _require_once(text, dependency, f"{family} fuzz manifest")
        expected_bins = tuple(
            (target, f"fuzz_targets/{target}.rs") for target in expected_targets[family]
        )
        if _manifest_bins(text, f"{family} fuzz manifest") != expected_bins:
            raise ValueError(f"{family} fuzz manifest target inventory changed")
        manifests[family] = {
            "bytes": len(payload),
            "path": relative,
            "sha256": digest,
        }

    smoke = texts["scripts/fuzz_smoke.sh"]
    for fragment in (
        f'PINNED_NIGHTLY="{PINNED_NIGHTLY}"',
        f'PINNED_CARGO_FUZZ_VERSION="{PINNED_CARGO_FUZZ}"',
        'fuzz_run=(\n  cargo "+$PINNED_NIGHTLY" fuzz run\n  --codegen-units "$CODEGEN_UNITS"\n)',
        '"-runs=$RUNS"',
        '"-rss_limit_mb=$RSS_LIMIT_MB"',
        '"-max_total_time=$MAX_TOTAL_TIME"',
    ):
        _require_once(smoke, fragment, "fuzz smoke contract")
    norito_array = "  targets=(\n" + "".join(
        f"    {target}\n" for target in NORITO_TARGETS
    ) + "  )"
    ivm_array = "  ivm_targets=(\n" + "".join(
        f"    {target}\n" for target in IVM_TARGETS
    ) + "  )"
    _require_once(smoke, norito_array, "fuzz smoke contract")
    _require_once(smoke, ivm_array, "fuzz smoke contract")

    return dict(sorted(digests.items())), {
        "manifests": manifests,
        "pinned_cargo_fuzz": PINNED_CARGO_FUZZ,
        "pinned_host": PINNED_HOST,
        "pinned_nightly": PINNED_NIGHTLY,
        "targets": {
            "ivm": list(IVM_TARGETS),
            "norito": list(NORITO_TARGETS),
        },
    }


def _flags() -> dict[str, bool]:
    return {
        "artifact_lookup_started": False,
        "cargo_fuzz_started": False,
        "cargo_started": False,
        "network_started": False,
        "rustc_started": False,
        "rustup_started": False,
        "source_snapshot_created": False,
        "target_created": False,
        "tools_resolved": False,
        "transcript_created": False,
        "workload_started": False,
    }


def _blocked_report(
    expected_source_commit: str,
    qualification: dict[str, Any],
    digests: dict[str, str],
    source_contract: dict[str, Any],
) -> dict[str, Any]:
    return {
        "blockers": [QUALIFICATION_BLOCKER],
        "expected_source_commit": expected_source_commit,
        **_flags(),
        "qualification": qualification["qualification"],
        "reserved_execution_contract": qualification["execution_contract"],
        "reserved_input_contract": {
            key: qualification[key]
            for key in (
                "cargo_cache",
                "cargo_fuzz",
                "fuzz_workspaces",
                "input_bundle",
                "nightly_toolchain",
                "rustup",
            )
        },
        "schema_version": SCHEMA_VERSION,
        "source_contract": source_contract,
        "source_sha256": digests,
        "status": "blocked",
    }


def _invalid_report(expected_source_commit: str, error: str) -> dict[str, Any]:
    return {
        "blockers": [error],
        "expected_source_commit": expected_source_commit,
        **_flags(),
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
                raise OSError("fuzz evidence write did not make progress")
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

        # This read and exact pending-state comparison intentionally precede
        # source inspection and every artifact, environment, or tool decision.
        qualification = load_pending_qualification(qualification_path)
        digests, source_contract = inspect_contract(root)
        report = _blocked_report(
            args.expected_source_commit, qualification, digests, source_contract
        )
        if args.json_out is None:
            print(json.dumps(report, sort_keys=True, separators=(",", ":"), allow_nan=False))
        else:
            _write_report(args.json_out, root, report)
        print(f"authenticated nightly fuzz gate blocked: {QUALIFICATION_BLOCKER}", file=sys.stderr)
        return 1
    except (OSError, ValueError) as error:
        if args.json_out is not None and root is not None and not os.path.lexists(args.json_out):
            try:
                _write_report(
                    args.json_out,
                    root,
                    _invalid_report(args.expected_source_commit, str(error)),
                )
            except (OSError, ValueError):
                pass
        print(f"authenticated nightly fuzz contract is invalid: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(run())
