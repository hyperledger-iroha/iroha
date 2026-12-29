#!/usr/bin/env python3
"""Compare authenticated alternating Cargo profile repetitions."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import stat
import statistics
import sys
from pathlib import Path, PurePosixPath
from typing import Any, Iterable, Sequence
from urllib.parse import quote, unquote, urlsplit


SCHEMA_VERSION = 3
PAIRED_SCHEMA_VERSION = 4
REPORT_SCHEMA_VERSION = 1
COMPILE_UNIT_IDENTITY = "cargo-package-target-features-profile-v3"
PAIRED_COMPILE_UNIT_IDENTITY = "iroha-cargo-compiler-unit-v4"
REQUIRED_RUST_RELEASE = "1.93.1"
DEFAULT_MAX_REGRESSION_PERCENT = 5.0
REQUIRED_MODES = ("cold", "warm")
REPETITIONS_PER_MODE = 3
REQUIRED_LANES = {
    "iroha_data_model_lib": ("build", "-p", "iroha_data_model", "--lib"),
    "irohad_iroha3d": ("build", "-p", "irohad", "--bin", "iroha3d"),
    "iroha_cli_iroha": ("build", "-p", "iroha_cli", "--bin", "iroha"),
    "workspace_release": ("build", "--workspace", "--release"),
}
STRICT_IMPROVEMENT_LANES = frozenset(
    {"irohad_iroha3d", "iroha_cli_iroha", "workspace_release"}
)
METRICS = (
    "elapsed_ns",
    "child_cpu_seconds",
    "peak_rss_bytes",
    "target_bytes",
)
EXPECTED_REPORTS_PER_REVISION = (
    len(REQUIRED_LANES) * len(REQUIRED_MODES) * REPETITIONS_PER_MODE
)
EMPTY_TREE_SHA256 = hashlib.sha256(b"").hexdigest()
UNQUALIFIED_PAIR_RECEIPT_CODE = (
    "profile_evidence.cold_warm_pair_receipt_unavailable"
)
UNQUALIFIED_KERNEL_ISOLATION_CODE = (
    "profile_evidence.kernel_write_isolation_unavailable"
)
PAIR_SCHEMA = "iroha-cargo-cold-warm-pair-v1"
COLD_RECEIPT_SCHEMA = "iroha-cargo-cold-final-receipt-v1"
CONTINUATION_FIELDS = (
    "execution_source",
    "cargo_cache",
    "rustup",
    "tools",
    "home",
    "tmp",
    "target",
)
MAX_PROFILE_REPORT_BYTES = 64 * 1024 * 1024
MAX_MESSAGE_LOG_BYTES = 512 * 1024 * 1024
MAX_MESSAGE_LINE_BYTES = 64 * 1024 * 1024
MAX_RECEIPT_BYTES = 64 * 1024
MAX_SESSION_CONTROL_BYTES = 2 * 1024 * 1024
MAX_COMPILER_UNITS = 250_000
MANIFEST_MEMBER_MAX_BYTES = {
    "session_marker": MAX_SESSION_CONTROL_BYTES,
    "pair_marker": MAX_SESSION_CONTROL_BYTES,
    "cold_final_receipt": MAX_RECEIPT_BYTES,
    "profile_report": MAX_PROFILE_REPORT_BYTES,
    "cargo_messages": MAX_MESSAGE_LOG_BYTES,
    "cargo_stderr": MAX_MESSAGE_LOG_BYTES,
}


class ProfileContractError(ValueError):
    """One profile set violates the qualification contract."""


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--baseline",
        type=Path,
        nargs="+",
        required=True,
    )
    parser.add_argument(
        "--candidate",
        type=Path,
        nargs="+",
        required=True,
    )
    parser.add_argument("--max-regression-percent", type=float, default=5.0)
    parser.add_argument("--json-out", type=Path, required=True)
    args = parser.parse_args(argv)
    if args.max_regression_percent < 0 or not math.isfinite(
        args.max_regression_percent
    ):
        parser.error("--max-regression-percent must be finite and non-negative")
    for option, paths in (("--baseline", args.baseline), ("--candidate", args.candidate)):
        if len(paths) != EXPECTED_REPORTS_PER_REVISION:
            parser.error(
                f"{option} requires exactly {EXPECTED_REPORTS_PER_REVISION} reports"
            )
    return args


def _require_dict(value: Any, label: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ProfileContractError(f"{label} must be a JSON object")
    return value


def _require_int(value: Any, label: str, *, minimum: int = 0) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < minimum:
        raise ProfileContractError(f"{label} must be an integer >= {minimum}")
    return value


def _require_number(value: Any, label: str, *, minimum: float = 0.0) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ProfileContractError(f"{label} must be numeric")
    result = float(value)
    if not math.isfinite(result) or result < minimum:
        raise ProfileContractError(f"{label} must be finite and >= {minimum}")
    return result


def _require_string(value: Any, label: str, *, maximum: int = 1_048_576) -> str:
    if not isinstance(value, str) or not value or len(value) > maximum:
        raise ProfileContractError(f"{label} must be a non-empty string")
    return value


def _require_sha256(value: Any, label: str) -> str:
    digest = _require_string(value, label)
    if len(digest) != 64 or any(
        character not in "0123456789abcdef" for character in digest
    ):
        raise ProfileContractError(
            f"{label} must be a lowercase 64-character SHA-256"
        )
    return digest


def _require_git_sha(value: Any, label: str) -> str:
    revision = _require_string(value, label)
    if len(revision) != 40 or any(
        character not in "0123456789abcdef" for character in revision
    ):
        raise ProfileContractError(
            f"{label} must be a lowercase 40-character Git commit"
        )
    return revision


def _require_exact_fields(
    value: dict[str, Any], expected: set[str], label: str
) -> None:
    actual = set(value)
    if actual != expected:
        missing = sorted(expected - actual)
        unexpected = sorted(actual - expected)
        details = []
        if missing:
            details.append(f"missing {', '.join(missing)}")
        if unexpected:
            details.append(f"unexpected {', '.join(unexpected)}")
        raise ProfileContractError(
            f"{label} has invalid fields: {'; '.join(details)}"
        )


def _source_fingerprint(value: Any, label: str) -> dict[str, Any]:
    fingerprint = _require_dict(value, label)
    _require_exact_fields(
        fingerprint, {"bytes", "deleted", "files", "sha256"}, label
    )
    return {
        "bytes": _require_int(fingerprint.get("bytes"), f"{label}.bytes"),
        "deleted": _require_int(fingerprint.get("deleted"), f"{label}.deleted"),
        "files": _require_int(fingerprint.get("files"), f"{label}.files"),
        "sha256": _require_sha256(fingerprint.get("sha256"), f"{label}.sha256"),
    }


def _tree_fingerprint(value: Any, label: str) -> dict[str, Any]:
    fingerprint = _require_dict(value, label)
    _require_exact_fields(
        fingerprint, {"bytes", "files", "records", "sha256"}, label
    )
    return {
        "bytes": _require_int(fingerprint.get("bytes"), f"{label}.bytes"),
        "files": _require_int(fingerprint.get("files"), f"{label}.files"),
        "records": _require_int(fingerprint.get("records"), f"{label}.records"),
        "sha256": _require_sha256(fingerprint.get("sha256"), f"{label}.sha256"),
    }


def _control_identity(value: Any, label: str) -> dict[str, Any]:
    control = _require_dict(value, label)
    _require_exact_fields(
        control, {"git_revision", "qualification_path", "source"}, label
    )
    qualification_path = _require_string(
        control.get("qualification_path"), f"{label}.qualification_path"
    )
    relative = PurePosixPath(qualification_path)
    if (
        relative.is_absolute()
        or qualification_path != relative.as_posix()
        or any(part in ("", ".", "..") for part in qualification_path.split("/"))
        or "\\" in qualification_path
    ):
        raise ProfileContractError(
            f"{label}.qualification_path must be a normalized relative path"
        )
    return {
        "git_revision": _require_git_sha(
            control.get("git_revision"), f"{label}.git_revision"
        ),
        "qualification_path": qualification_path,
        "source": _source_fingerprint(control.get("source"), f"{label}.source"),
    }


def _qualification_identity(value: Any, label: str) -> dict[str, Any]:
    qualification = _require_dict(value, label)
    _require_exact_fields(
        qualification,
        {
            "artifact_id",
            "bytes",
            "cargo_cache_bundle_bytes",
            "cargo_cache_bundle_sha256",
            "cargo_cache_tree",
            "reviewed_by",
            "sha256",
        },
        label,
    )
    artifact_id = _require_string(
        qualification.get("artifact_id"), f"{label}.artifact_id"
    )
    if (
        not artifact_id.isascii()
        or not artifact_id.isdecimal()
        or len(artifact_id) > 20
        or int(artifact_id) <= 0
    ):
        raise ProfileContractError(f"{label}.artifact_id must be positive decimal")
    if str(int(artifact_id)) != artifact_id:
        raise ProfileContractError(f"{label}.artifact_id must be canonical decimal")
    return {
        "artifact_id": artifact_id,
        "bytes": _require_int(
            qualification.get("bytes"), f"{label}.bytes", minimum=1
        ),
        "cargo_cache_bundle_bytes": _require_int(
            qualification.get("cargo_cache_bundle_bytes"),
            f"{label}.cargo_cache_bundle_bytes",
            minimum=1,
        ),
        "cargo_cache_bundle_sha256": _require_sha256(
            qualification.get("cargo_cache_bundle_sha256"),
            f"{label}.cargo_cache_bundle_sha256",
        ),
        "cargo_cache_tree": _tree_fingerprint(
            qualification.get("cargo_cache_tree"), f"{label}.cargo_cache_tree"
        ),
        "reviewed_by": _require_string(
            qualification.get("reviewed_by"), f"{label}.reviewed_by"
        ),
        "sha256": _require_sha256(
            qualification.get("sha256"), f"{label}.sha256"
        ),
    }


def _adjacent_name(value: Any, label: str) -> str:
    name = _require_string(value, label, maximum=255)
    relative = PurePosixPath(name)
    if (
        relative.is_absolute()
        or len(relative.parts) != 1
        or relative.name != name
        or name in (".", "..")
        or "\\" in name
    ):
        raise ProfileContractError(f"{label} must name an adjacent file")
    return name


def _timing_identity(value: Any, label: str) -> dict[str, Any] | None:
    if value is None:
        return None
    timing = _require_dict(value, label)
    _require_exact_fields(timing, {"bytes", "path", "sha256"}, label)
    if timing.get("path") != "cargo-timings/cargo-timing.html":
        raise ProfileContractError(f"{label}.path is invalid")
    return {
        "bytes": _require_int(timing.get("bytes"), f"{label}.bytes", minimum=1),
        "path": "cargo-timings/cargo-timing.html",
        "sha256": _require_sha256(timing.get("sha256"), f"{label}.sha256"),
    }


def _stable_regular_bytes(
    path: Path,
    label: str,
    *,
    maximum_bytes: int | None = None,
    reject_hardlinks: bool = False,
) -> bytes:
    payload, _ = _read_regular_anchored(
        path,
        label,
        maximum_bytes=maximum_bytes,
        reject_hardlinks=reject_hardlinks,
    )
    return payload


def _read_regular_anchored(
    path: Path,
    label: str,
    *,
    maximum_bytes: int | None,
    reject_hardlinks: bool,
) -> tuple[bytes, tuple[int, ...]]:
    """Read one named leaf through a held parent and one no-follow leaf FD."""

    absolute = path.absolute()
    parent_descriptor: int | None = None
    descriptor: int | None = None
    try:
        parent_descriptor = os.open(
            absolute.parent,
            os.O_RDONLY
            | getattr(os, "O_DIRECTORY", 0)
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
        )
        before = os.stat(
            absolute.name, dir_fd=parent_descriptor, follow_symlinks=False
        )
        if not stat.S_ISREG(before.st_mode):
            raise ProfileContractError(f"{label} must be a regular file")
        if reject_hardlinks and before.st_nlink != 1:
            raise ProfileContractError(f"{label} must be a single-link regular file")
        if maximum_bytes is not None and before.st_size > maximum_bytes:
            raise ProfileContractError(
                f"{label} exceeds the {maximum_bytes}-byte validation limit"
            )
        descriptor = os.open(
            absolute.name,
            os.O_RDONLY
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
            dir_fd=parent_descriptor,
        )
        opened = os.fstat(descriptor)
        identity = _stream_identity(before)
        if _stream_identity(opened) != identity:
            raise ProfileContractError(f"{label} changed before it was opened")
        chunks: list[bytes] = []
        total = 0
        while True:
            chunk = os.read(descriptor, 1024 * 1024)
            if not chunk:
                break
            total += len(chunk)
            if maximum_bytes is not None and total > maximum_bytes:
                raise ProfileContractError(f"{label} exceeds the byte limit")
            chunks.append(chunk)
        after = os.fstat(descriptor)
        named = os.stat(
            absolute.name, dir_fd=parent_descriptor, follow_symlinks=False
        )
    except ProfileContractError:
        raise
    except OSError as error:
        raise ProfileContractError(f"unable to read {label}: {error}") from error
    finally:
        if descriptor is not None:
            os.close(descriptor)
        if parent_descriptor is not None:
            os.close(parent_descriptor)
    payload = b"".join(chunks)
    if (
        _stream_identity(after) != identity
        or _stream_identity(named) != identity
        or len(payload) != before.st_size
    ):
        raise ProfileContractError(f"{label} changed while it was read")
    return payload, identity


def _strict_json(payload: bytes, label: str) -> Any:
    """Decode JSON while rejecting duplicate names and non-finite constants."""

    def object_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, value in pairs:
            if key in result:
                raise ProfileContractError(f"{label} contains duplicate field {key!r}")
            result[key] = value
        return result

    def reject_constant(value: str) -> None:
        raise ProfileContractError(f"{label} contains non-finite number {value}")

    try:
        return json.loads(
            payload,
            object_pairs_hook=object_pairs,
            parse_constant=reject_constant,
        )
    except ProfileContractError:
        raise
    except (UnicodeDecodeError, json.JSONDecodeError, RecursionError, ValueError) as error:
        raise ProfileContractError(f"unable to read {label}: {error}") from error


def _stable_evidence_file(
    path: Path, label: str, *, maximum_bytes: int
) -> tuple[bytes, tuple[int, ...]]:
    return _read_regular_anchored(
        path,
        label,
        maximum_bytes=maximum_bytes,
        reject_hardlinks=True,
    )


def _recheck_evidence_file(
    path: Path,
    label: str,
    expected_payload: bytes,
    expected_identity: tuple[int, ...],
    *,
    maximum_bytes: int = MAX_SESSION_CONTROL_BYTES,
) -> None:
    payload, identity = _stable_evidence_file(
        path, label, maximum_bytes=maximum_bytes
    )
    if payload != expected_payload or identity != expected_identity:
        raise ProfileContractError(f"{label} changed during comparison")


def _inode_identity(value: Any, label: str) -> dict[str, int]:
    identity = _require_dict(value, label)
    _require_exact_fields(identity, {"device", "inode"}, label)
    return {
        "device": _require_int(identity.get("device"), f"{label}.device"),
        "inode": _require_int(identity.get("inode"), f"{label}.inode", minimum=1),
    }


def _continuation(value: Any, label: str) -> dict[str, dict[str, Any]]:
    continuation = _require_dict(value, label)
    _require_exact_fields(continuation, set(CONTINUATION_FIELDS), label)
    return {
        field: _tree_fingerprint(continuation.get(field), f"{label}.{field}")
        for field in CONTINUATION_FIELDS
    }


def _normalized_package_id(
    package_id: str,
    *,
    schema_version: int = SCHEMA_VERSION,
    source_root: str | None = None,
) -> str:
    """Retain Cargo's complete unique package identifier.

    The path source is part of Cargo's uniqueness contract. Erasing it merges
    distinct local packages that happen to share a name and version, which
    undercounts compiler artifacts. Comparisons use compile-unit counts while
    each report authenticates its own exact inventory.
    """
    if schema_version == SCHEMA_VERSION:
        return package_id
    if schema_version != PAIRED_SCHEMA_VERSION or source_root is None:
        raise ProfileContractError("schema-v4 package identity requires a source root")
    if not package_id.startswith("path+file://"):
        return package_id
    source, separator, fragment = package_id.partition("#")
    if not separator:
        raise ProfileContractError("schema-v4 path package ID has no fragment")
    parsed = urlsplit(source.removeprefix("path+"))
    if parsed.scheme != "file" or parsed.query or parsed.fragment:
        raise ProfileContractError("schema-v4 path package ID has invalid URL fields")
    root = PurePosixPath(source_root)
    if (
        not root.is_absolute()
        or root.as_posix() != source_root
        or any(part in ("", ".", "..") for part in root.parts[1:])
    ):
        raise ProfileContractError(
            "schema-v4 package_id_source_root must be a normalized absolute POSIX path"
        )
    try:
        decoded = unquote(parsed.path, errors="strict")
    except (UnicodeDecodeError, ValueError) as error:
        raise ProfileContractError(
            "schema-v4 path package ID has invalid escaping"
        ) from error
    if quote(decoded, safe="/:-._~") != parsed.path:
        raise ProfileContractError(
            "schema-v4 path package ID is not canonically escaped"
        )
    if parsed.netloc:
        raise ProfileContractError(
            "schema-v4 path package ID has a remote file authority"
        )
    package_path = PurePosixPath(decoded)
    if (
        not package_path.is_absolute()
        or package_path.as_posix() != decoded
        or decoded != "/" and decoded.endswith("/")
        or any(part in ("", ".", "..") for part in package_path.parts[1:])
    ):
        raise ProfileContractError(
            "schema-v4 path package ID is not a normalized absolute path"
        )
    try:
        relative = package_path.relative_to(root)
    except ValueError as error:
        raise ProfileContractError(
            "schema-v4 path package ID escapes package_id_source_root"
        ) from error
    workspace_path = "/workspace"
    if relative.parts:
        workspace_path += "/" + "/".join(
            quote(part, safe="-._~") for part in relative.parts
        )
    return f"path+file://{workspace_path}#{fragment}"


def _package_source_root(value: Any, label: str) -> str:
    source_root = _require_string(value, label, maximum=4096)
    root = PurePosixPath(source_root)
    if (
        not root.is_absolute()
        or root.as_posix() != source_root
        or any(part in ("", ".", "..") for part in root.parts[1:])
    ):
        raise ProfileContractError(
            f"{label} must be a normalized absolute POSIX path"
        )
    return source_root


def _string_array(value: Any, label: str) -> list[str]:
    if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
        raise ProfileContractError(f"{label} must be a string array")
    return value


def _artifact_unit(
    message: dict[str, Any],
    label: str,
    *,
    schema_version: int = SCHEMA_VERSION,
    source_root: str | None = None,
) -> dict[str, Any] | None:
    if message.get("reason") != "compiler-artifact":
        return None
    target = _require_dict(message.get("target"), f"{label}.target")
    profile = _require_dict(message.get("profile"), f"{label}.profile")
    package_id = _require_string(message.get("package_id"), f"{label}.package_id")
    if not isinstance(message.get("fresh"), bool):
        raise ProfileContractError(f"{label}.fresh must be a boolean")
    name = _require_string(target.get("name"), f"{label}.target.name")
    try:
        json.dumps(profile, sort_keys=True, separators=(",", ":"))
    except (TypeError, ValueError) as error:
        raise ProfileContractError(f"{label}.profile is not canonical JSON") from error
    return {
        "crate_types": sorted(
            _string_array(target.get("crate_types"), f"{label}.target.crate_types")
        ),
        "features": sorted(
            _string_array(message.get("features"), f"{label}.features")
        ),
        "kind": sorted(_string_array(target.get("kind"), f"{label}.target.kind")),
        "name": name,
        "package_id": _normalized_package_id(
            package_id,
            schema_version=schema_version,
            source_root=source_root,
        ),
        "profile": profile,
    }


def _cargo_inventory(
    payload: bytes,
    label: str,
    *,
    schema_version: int = SCHEMA_VERSION,
    source_root: str | None = None,
) -> tuple[list[dict[str, Any]], int, int]:
    try:
        lines = payload.decode("utf-8").splitlines()
    except UnicodeDecodeError as error:
        raise ProfileContractError(f"{label} is not UTF-8") from error
    units: dict[bytes, dict[str, Any]] = {}
    freshness: dict[bytes, bool] = {}
    for line_number, line in enumerate(lines, start=1):
        if line_number > MAX_COMPILER_UNITS * 4:
            raise ProfileContractError(f"{label} has too many Cargo message lines")
        if not line.strip():
            continue
        encoded = line.encode("utf-8")
        if len(encoded) > MAX_MESSAGE_LINE_BYTES:
            raise ProfileContractError(f"{label}:{line_number} exceeds the line limit")
        message = _strict_json(encoded, f"{label}:{line_number}")
        if not isinstance(message, dict):
            raise ProfileContractError(
                f"{label}:{line_number} must be a Cargo JSON object"
            )
        unit = _artifact_unit(
            message,
            f"{label}:{line_number}",
            schema_version=schema_version,
            source_root=source_root,
        )
        if unit is None:
            continue
        key = json.dumps(
            unit, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode("utf-8")
        units[key] = unit
        freshness[key] = freshness.get(key, True) and bool(message.get("fresh", False))
        if len(units) > MAX_COMPILER_UNITS:
            raise ProfileContractError(f"{label} has too many compiler units")
    keys = sorted(units)
    inventory = [units[key] for key in keys]
    fresh = sum(freshness[key] for key in keys)
    return inventory, fresh, len(inventory) - fresh


def _stream_identity(metadata: Any) -> tuple[int, ...]:
    return (
        metadata.st_dev,
        metadata.st_ino,
        metadata.st_mode,
        metadata.st_nlink,
        metadata.st_size,
        metadata.st_mtime_ns,
        metadata.st_ctime_ns,
    )


def _open_streamed_regular(
    path: Path, label: str, *, maximum_bytes: int
) -> tuple[int, int, str, tuple[int, ...]]:
    absolute = path.absolute()
    parent_descriptor: int | None = None
    descriptor: int | None = None
    try:
        parent_descriptor = os.open(
            absolute.parent,
            os.O_RDONLY
            | getattr(os, "O_DIRECTORY", 0)
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
        )
        before = os.stat(
            absolute.name, dir_fd=parent_descriptor, follow_symlinks=False
        )
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or before.st_size > maximum_bytes
        ):
            raise ProfileContractError(
                f"{label} must be a bounded single-link regular file"
            )
        descriptor = os.open(
            absolute.name,
            os.O_RDONLY
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
            dir_fd=parent_descriptor,
        )
        opened = os.fstat(descriptor)
    except ProfileContractError:
        if descriptor is not None:
            os.close(descriptor)
        if parent_descriptor is not None:
            os.close(parent_descriptor)
        raise
    except OSError as error:
        if descriptor is not None:
            os.close(descriptor)
        if parent_descriptor is not None:
            os.close(parent_descriptor)
        raise ProfileContractError(f"unable to open {label}: {error}") from error
    identity = _stream_identity(before)
    if _stream_identity(opened) != identity:
        os.close(descriptor)
        os.close(parent_descriptor)
        raise ProfileContractError(f"{label} changed before it was opened")
    return descriptor, parent_descriptor, absolute.name, identity


def _finish_streamed_regular(
    descriptor: int,
    parent_descriptor: int,
    name: str,
    label: str,
    expected_identity: tuple[int, ...],
) -> None:
    try:
        after = os.fstat(descriptor)
        named = os.stat(name, dir_fd=parent_descriptor, follow_symlinks=False)
    except OSError as error:
        raise ProfileContractError(f"unable to reauthenticate {label}: {error}") from error
    if (
        _stream_identity(after) != expected_identity
        or _stream_identity(named) != expected_identity
    ):
        raise ProfileContractError(f"{label} changed while it was streamed")


def _stream_cargo_inventory(
    path: Path,
    label: str,
    *,
    schema_version: int,
    source_root: str | None,
) -> tuple[
    list[dict[str, Any]],
    int,
    int,
    int,
    str,
    tuple[int, ...],
    ProfileContractError | None,
]:
    descriptor, parent_descriptor, name, identity = _open_streamed_regular(
        path, label, maximum_bytes=MAX_MESSAGE_LOG_BYTES
    )
    digest = hashlib.sha256()
    total = 0
    line_number = 0
    units: dict[bytes, dict[str, Any]] = {}
    freshness: dict[bytes, bool] = {}
    deferred_error: ProfileContractError | None = None
    try:
        with os.fdopen(descriptor, "rb", closefd=False) as stream:
            while True:
                line = stream.readline(MAX_MESSAGE_LINE_BYTES + 1)
                if not line:
                    break
                line_number += 1
                total += len(line)
                if total > MAX_MESSAGE_LOG_BYTES:
                    raise ProfileContractError(f"{label} exceeds the byte limit")
                digest.update(line)
                if deferred_error is not None:
                    continue
                try:
                    if line_number > MAX_COMPILER_UNITS * 4:
                        raise ProfileContractError(
                            f"{label} has too many Cargo message lines"
                        )
                    if len(line) > MAX_MESSAGE_LINE_BYTES or not line.endswith(b"\n"):
                        raise ProfileContractError(
                            f"{label}:{line_number} is oversized or unterminated"
                        )
                    if not line.strip():
                        continue
                    message = _strict_json(line, f"{label}:{line_number}")
                    if not isinstance(message, dict):
                        raise ProfileContractError(
                            f"{label}:{line_number} must be a Cargo JSON object"
                        )
                    unit = _artifact_unit(
                        message,
                        f"{label}:{line_number}",
                        schema_version=schema_version,
                        source_root=source_root,
                    )
                    if unit is None:
                        continue
                    key = json.dumps(
                        unit,
                        ensure_ascii=False,
                        sort_keys=True,
                        separators=(",", ":"),
                    ).encode("utf-8")
                    units[key] = unit
                    freshness[key] = freshness.get(key, True) and message["fresh"]
                    if len(units) > MAX_COMPILER_UNITS:
                        raise ProfileContractError(
                            f"{label} has too many compiler units"
                        )
                except ProfileContractError as error:
                    deferred_error = error
        _finish_streamed_regular(
            descriptor, parent_descriptor, name, label, identity
        )
    finally:
        os.close(descriptor)
        os.close(parent_descriptor)
    keys = sorted(units)
    inventory = [units[key] for key in keys]
    fresh = sum(freshness[key] for key in keys)
    return (
        inventory,
        fresh,
        len(inventory) - fresh,
        total,
        digest.hexdigest(),
        identity,
        deferred_error,
    )


def _stream_regular_digest(
    path: Path, label: str, *, maximum_bytes: int
) -> tuple[int, str, tuple[int, ...]]:
    descriptor, parent_descriptor, name, identity = _open_streamed_regular(
        path, label, maximum_bytes=maximum_bytes
    )
    digest = hashlib.sha256()
    total = 0
    try:
        while True:
            chunk = os.read(descriptor, 1024 * 1024)
            if not chunk:
                break
            total += len(chunk)
            if total > maximum_bytes:
                raise ProfileContractError(f"{label} exceeds the byte limit")
            digest.update(chunk)
        _finish_streamed_regular(
            descriptor, parent_descriptor, name, label, identity
        )
    finally:
        os.close(descriptor)
        os.close(parent_descriptor)
    return total, digest.hexdigest(), identity


def _load_message_log(
    report_path: Path,
    result: dict[str, Any],
    *,
    schema_version: int,
    source_root: str | None,
) -> tuple[int, str, list[dict[str, Any]], int, int, Path, tuple[int, ...]]:
    name = _adjacent_name(
        result.get("message_log"), f"{report_path}.result.message_log"
    )
    message_path = report_path.parent / name
    label = f"Cargo message log {message_path}"
    (
        inventory,
        fresh,
        compiled,
        size,
        digest,
        identity,
        parse_error,
    ) = _stream_cargo_inventory(
        message_path,
        label,
        schema_version=schema_version,
        source_root=source_root,
    )
    if size != _require_int(
        result.get("message_log_bytes"), f"{report_path}.result.message_log_bytes"
    ) or digest != _require_sha256(
        result.get("message_log_sha256"), f"{report_path}.result.message_log_sha256"
    ):
        raise ProfileContractError(f"{report_path} Cargo message log authentication failed")
    if parse_error is not None:
        raise parse_error
    return size, digest, inventory, fresh, compiled, message_path, identity


def _rss_bytes(result: dict[str, Any], label: str) -> int:
    raw = _require_int(result.get("max_rss_raw"), f"{label}.max_rss_raw")
    before = _require_int(
        result.get("max_rss_raw_before", 0), f"{label}.max_rss_raw_before"
    )
    unit = result.get("max_rss_unit")
    if unit == "bytes":
        scale = 1
    elif unit == "KiB":
        scale = 1024
    else:
        raise ProfileContractError(f"{label}.max_rss_unit is unsupported")
    if raw < before:
        raise ProfileContractError(f"{label}.max_rss_raw is below its pre-run value")
    # ru_maxrss is already a high-water mark, not an additive counter.  The
    # post-run value is the recorded peak; subtracting two high-water marks can
    # manufacture a zero that was never a measured peak.
    return raw * scale


def _normalized_cargo_args(value: Any, label: str) -> tuple[str, ...]:
    if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
        raise ProfileContractError(f"{label} must be a string array")
    controls_with_value = {"--message-format", "--jobs", "-j"}
    ignored_flags = {"--locked", "--offline", "--timings"}
    normalized: list[str] = []
    index = 0
    while index < len(value):
        argument = value[index]
        if argument in ignored_flags:
            index += 1
            continue
        if argument in controls_with_value:
            if index + 1 >= len(value):
                raise ProfileContractError(f"{label} ends with {argument}")
            index += 2
            continue
        if argument.startswith(("--message-format=", "--timings=", "--jobs=")):
            index += 1
            continue
        if argument.startswith("-j") and argument != "-j":
            index += 1
            continue
        normalized.append(argument)
        index += 1
    return tuple(normalized)


def _lane(
    input_manifest: dict[str, Any], label: str, *, schema_version: int
) -> str:
    reported = input_manifest.get("label")
    if reported not in REQUIRED_LANES:
        raise ProfileContractError(f"{label}.label is not a required lane")
    cargo_args = input_manifest.get("cargo_args")
    if schema_version == PAIRED_SCHEMA_VERSION:
        expected = (
            REQUIRED_LANES[reported][:1]
            + ("--locked", "--offline")
            + REQUIRED_LANES[reported][1:]
            + ("--message-format", "json-render-diagnostics", "--timings", "--jobs", "1")
        )
        if not isinstance(cargo_args, list) or tuple(cargo_args) != expected:
            raise ProfileContractError(
                f"{label}.cargo_args must be the fixed paired lane argument vector"
            )
        actual = REQUIRED_LANES[reported]
    else:
        actual = _normalized_cargo_args(cargo_args, f"{label}.cargo_args")
    if actual != REQUIRED_LANES[reported]:
        raise ProfileContractError(
            f"{label}.cargo_args does not match lane {reported}: {actual!r}"
        )
    return reported


def _strict_tool(value: Any, label: str, *, versioned: bool) -> dict[str, str]:
    tool = _require_dict(value, label)
    fields = {
        "discovered_path",
        "launcher_path",
        "launcher_sha256",
        "resolved_path",
        "sha256",
    }
    if versioned:
        fields.add("version")
    _require_exact_fields(tool, fields, label)
    result = {
        field: _require_string(tool.get(field), f"{label}.{field}", maximum=65_536)
        for field in fields
        if field not in {"launcher_sha256", "sha256"}
    }
    result["launcher_sha256"] = _require_sha256(
        tool.get("launcher_sha256"), f"{label}.launcher_sha256"
    )
    result["sha256"] = _require_sha256(tool.get("sha256"), f"{label}.sha256")
    return result


def _strict_toolchain(value: Any, label: str) -> dict[str, Any]:
    toolchain = _require_dict(value, label)
    _require_exact_fields(toolchain, {"cargo", "git", "rustc"}, label)
    return {
        "cargo": _strict_tool(toolchain.get("cargo"), f"{label}.cargo", versioned=True),
        "git": _strict_tool(toolchain.get("git"), f"{label}.git", versioned=False),
        "rustc": _strict_tool(toolchain.get("rustc"), f"{label}.rustc", versioned=True),
    }


def _strict_host(value: Any, label: str) -> dict[str, Any]:
    host = _require_dict(value, label)
    fields = {
        "logical_cpus",
        "machine",
        "platform",
        "processor",
        "python_implementation",
        "python_version",
        "system",
    }
    _require_exact_fields(host, fields, label)
    result = {
        "logical_cpus": _require_int(
            host.get("logical_cpus"), f"{label}.logical_cpus", minimum=1
        ),
        **{
            field: _require_string(host.get(field), f"{label}.{field}", maximum=4096)
            for field in fields - {"logical_cpus"}
        },
    }
    if result["system"] != "Linux":
        raise ProfileContractError(f"{label}.system must be Linux")
    return result


def _strict_selected_env(value: Any, label: str) -> dict[str, str]:
    selected = _require_dict(value, label)
    allowed = {
        "CARGO_INCREMENTAL",
        "CARGO_PROFILE_DEV_CODEGEN_UNITS",
        "CARGO_PROFILE_DEV_DEBUG",
        "CARGO_PROFILE_DEV_INCREMENTAL",
        "CARGO_PROFILE_RELEASE_CODEGEN_UNITS",
        "CARGO_PROFILE_RELEASE_DEBUG",
        "CARGO_PROFILE_RELEASE_INCREMENTAL",
        "MACOSX_DEPLOYMENT_TARGET",
        "SOURCE_DATE_EPOCH",
    }
    if not set(selected) <= allowed:
        raise ProfileContractError(f"{label} contains unsupported environment fields")
    return {
        key: _require_string(value, f"{label}.{key}", maximum=4096)
        for key, value in sorted(selected.items())
    }


def _receipt_reference(
    value: Any, report_path: Path, label: str
) -> tuple[dict[str, Any], bytes, dict[str, Any], tuple[int, ...], Path]:
    reference = _require_dict(value, label)
    _require_exact_fields(reference, {"bytes", "file", "sha256"}, label)
    name = _adjacent_name(reference.get("file"), f"{label}.file")
    size = _require_int(reference.get("bytes"), f"{label}.bytes", minimum=1)
    if size > MAX_RECEIPT_BYTES:
        raise ProfileContractError(f"{label}.bytes exceeds the receipt validation limit")
    digest = _require_sha256(reference.get("sha256"), f"{label}.sha256")
    receipt_path = report_path.parent / name
    payload, identity = _stable_evidence_file(
        receipt_path,
        f"cold-final receipt {receipt_path}",
        maximum_bytes=MAX_RECEIPT_BYTES,
    )
    if len(payload) != size or hashlib.sha256(payload).hexdigest() != digest:
        raise ProfileContractError(f"{label} authentication failed")
    document = _require_dict(_strict_json(payload, str(receipt_path)), str(receipt_path))
    canonical = (
        json.dumps(document, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    ).encode("utf-8")
    if payload != canonical:
        raise ProfileContractError(f"{label} is not canonical JSON bytes")
    return (
        {"bytes": size, "file": name, "sha256": digest},
        payload,
        document,
        identity,
        receipt_path,
    )


def _derived_pair_id(
    session_id: str, revision_role: str, lane: str, repetition: int
) -> str:
    payload = json.dumps(
        {
            "lane": lane,
            "repetition": repetition,
            "revision_role": revision_role,
            "schema": PAIR_SCHEMA,
            "session_id": session_id,
        },
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def _derived_capture_id(
    session_id: str, pair_id: str, mode: str, ordinal: int
) -> str:
    payload = json.dumps(
        {
            "mode": mode,
            "ordinal": ordinal,
            "pair_id": pair_id,
            "session_id": session_id,
        },
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def _paired_metadata(value: Any, report_path: Path, label: str) -> dict[str, Any]:
    pair = _require_dict(value, label)
    fields = {
        "capture_id",
        "cold_final_receipt",
        "lane",
        "mate_capture_id",
        "mate_ordinal",
        "mode",
        "pair_id",
        "repetition",
        "revision_role",
        "schema",
        "session_id",
        "session_ordinal",
        "state_root_identity",
        "target_root_identity",
    }
    if pair.get("mode") == "warm":
        fields.add("warm_initial")
    _require_exact_fields(pair, fields, label)
    if pair.get("schema") != PAIR_SCHEMA:
        raise ProfileContractError(f"{label}.schema is invalid")
    mode = pair.get("mode")
    if mode not in REQUIRED_MODES:
        raise ProfileContractError(f"{label}.mode must be cold or warm")
    role = pair.get("revision_role")
    if role not in ("baseline", "candidate"):
        raise ProfileContractError(f"{label}.revision_role is invalid")
    lane = pair.get("lane")
    if lane not in REQUIRED_LANES:
        raise ProfileContractError(f"{label}.lane is invalid")
    if mode == "cold":
        warm_initial = None
    else:
        warm_initial = _continuation(
            pair.get("warm_initial"), f"{label}.warm_initial"
        )
    reference, receipt_payload, receipt, receipt_identity, receipt_path = _receipt_reference(
        pair.get("cold_final_receipt"), report_path, f"{label}.cold_final_receipt"
    )
    return {
        "schema": PAIR_SCHEMA,
        "session_id": _require_sha256(pair.get("session_id"), f"{label}.session_id"),
        "session_ordinal": _require_int(
            pair.get("session_ordinal"), f"{label}.session_ordinal", minimum=1
        ),
        "revision_role": role,
        "lane": lane,
        "repetition": _require_int(
            pair.get("repetition"), f"{label}.repetition", minimum=1
        ),
        "mode": mode,
        "pair_id": _require_sha256(pair.get("pair_id"), f"{label}.pair_id"),
        "capture_id": _require_sha256(
            pair.get("capture_id"), f"{label}.capture_id"
        ),
        "mate_capture_id": _require_sha256(
            pair.get("mate_capture_id"), f"{label}.mate_capture_id"
        ),
        "mate_ordinal": _require_int(
            pair.get("mate_ordinal"), f"{label}.mate_ordinal", minimum=1
        ),
        "state_root_identity": _inode_identity(
            pair.get("state_root_identity"), f"{label}.state_root_identity"
        ),
        "target_root_identity": _inode_identity(
            pair.get("target_root_identity"), f"{label}.target_root_identity"
        ),
        "cold_final_receipt": reference,
        "receipt_payload": receipt_payload,
        "receipt": receipt,
        "receipt_identity": receipt_identity,
        "receipt_path": receipt_path,
        "warm_initial": warm_initial,
    }


def load_profile(path: Path) -> dict[str, Any]:
    try:
        raw, report_file_identity = _stable_evidence_file(
            path,
            f"profile report {path}",
            maximum_bytes=MAX_PROFILE_REPORT_BYTES,
        )
        document = _strict_json(raw, str(path))
    except UnicodeDecodeError as error:
        raise ProfileContractError(f"unable to read {path}: {error}") from error
    report = _require_dict(document, str(path))
    schema_version = report.get("schema_version")
    if schema_version not in (SCHEMA_VERSION, PAIRED_SCHEMA_VERSION):
        raise ProfileContractError(f"{path} uses an unsupported profile schema")
    if report.get("valid") is not True:
        if schema_version == SCHEMA_VERSION:
            raise ProfileContractError(f"{path} must be a valid schema-v3 profile")
        raise ProfileContractError(f"{path} must be a valid schema-v4 paired profile")
    if schema_version == PAIRED_SCHEMA_VERSION:
        _require_exact_fields(
            report,
            {
                "input",
                "input_sha256",
                "input_validation",
                "pair",
                "result",
                "schema_version",
                "valid",
            },
            str(path),
        )
    validation = _require_dict(report.get("input_validation"), f"{path}.input_validation")
    if schema_version == PAIRED_SCHEMA_VERSION:
        _require_exact_fields(
            validation,
            {
                "changed_fields",
                "error",
                "post_input",
                "post_input_sha256",
                "private_state_cleanup_error",
                "stable",
            },
            f"{path}.input_validation",
        )
    if validation.get("stable") is not True or validation.get("changed_fields") != []:
        raise ProfileContractError(f"{path} has unstable profile inputs")
    if schema_version == PAIRED_SCHEMA_VERSION and (
        validation.get("error") is not None
        or validation.get("private_state_cleanup_error") is not None
    ):
        raise ProfileContractError(f"{path} reports a paired input or cleanup error")
    inputs = _require_dict(report.get("input"), f"{path}.input")
    if schema_version == PAIRED_SCHEMA_VERSION:
        _require_exact_fields(
            inputs,
            {
                "cargo_args",
                "cargo_cache",
                "cargo_lock_bytes",
                "cargo_lock_sha256",
                "control",
                "execution_source",
                "git_revision",
                "host",
                "jobs",
                "label",
                "manifest_tree",
                "package_id_source_root",
                "path",
                "private_cargo_input",
                "private_rustup_input",
                "profile_mode",
                "qualification",
                "required_rust_release",
                "rustup_tree",
                "selected_env",
                "source",
                "target_initial",
                "toolchain",
            },
            f"{path}.input",
        )
    if (
        "cold_warm_pair_receipt" in inputs
        or "cold_warm_pair_receipt" in report
        or (schema_version == SCHEMA_VERSION and "pair" in report)
    ):
        raise ProfileContractError(
            f"{path} schema-v3 does not define a cold/warm pair receipt"
        )
    input_digest = _require_sha256(report.get("input_sha256"), f"{path}.input_sha256")
    if hashlib.sha256(
        json.dumps(
            inputs, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode("utf-8")
    ).hexdigest() != input_digest:
        raise ProfileContractError(f"{path}.input_sha256 is invalid")
    if (
        validation.get("post_input") != inputs
        or validation.get("post_input_sha256") != input_digest
    ):
        raise ProfileContractError(f"{path} post-run input identity differs")
    result = _require_dict(report.get("result"), f"{path}.result")
    if schema_version == PAIRED_SCHEMA_VERSION:
        _require_exact_fields(
            result,
            {
                "compiled_units",
                "ended_at_unix_ns",
                "elapsed_ns",
                "fresh_units",
                "max_rss_raw",
                "max_rss_raw_before",
                "max_rss_unit",
                "message_log",
                "message_log_bytes",
                "message_log_sha256",
                "platform",
                "returncode",
                "started_at_unix_ns",
                "stderr_log",
                "system_cpu_seconds",
                "target_final",
                "timings_html",
                "unit_identity",
                "unit_inventory",
                "unit_inventory_sha256",
                "user_cpu_seconds",
            },
            f"{path}.result",
        )
    if "cold_warm_pair_receipt" in result:
        raise ProfileContractError(
            f"{path} schema-v3 does not define a cold/warm pair receipt"
        )
    if _require_int(result.get("returncode"), f"{path}.result.returncode") != 0:
        raise ProfileContractError(f"{path} Cargo command did not succeed")
    mode = inputs.get("profile_mode")
    if mode not in REQUIRED_MODES:
        raise ProfileContractError(f"{path}.input.profile_mode must be cold or warm")
    if inputs.get("required_rust_release") != REQUIRED_RUST_RELEASE:
        raise ProfileContractError(f"{path} must use Rust {REQUIRED_RUST_RELEASE}")
    lane = _lane(inputs, str(path), schema_version=schema_version)
    expected_unit_identity = (
        PAIRED_COMPILE_UNIT_IDENTITY
        if schema_version == PAIRED_SCHEMA_VERSION
        else COMPILE_UNIT_IDENTITY
    )
    if result.get("unit_identity") != expected_unit_identity:
        raise ProfileContractError(f"{path} has the wrong unit identity schema")
    if schema_version == PAIRED_SCHEMA_VERSION:
        _require_string(
            result.get("platform"), f"{path}.result.platform", maximum=16_384
        )
        stderr_name = _adjacent_name(
            result.get("stderr_log"), f"{path}.result.stderr_log"
        )
        stderr_path = path.parent / stderr_name
        if result.get("timings_html") is not None:
            raise ProfileContractError(
                f"{path}.result.timings_html must be null for sealed paired evidence"
            )
    if schema_version == PAIRED_SCHEMA_VERSION:
        package_id_source_root = _package_source_root(
            inputs.get("package_id_source_root"),
            f"{path}.input.package_id_source_root",
        )
    else:
        package_id_source_root = None
        stderr_path = None
    (
        message_size,
        message_digest,
        inventory,
        fresh_units,
        compiled_units,
        message_path,
        message_identity,
    ) = _load_message_log(
        path,
        result,
        schema_version=schema_version,
        source_root=package_id_source_root,
    )
    if result.get("unit_inventory") != inventory:
        raise ProfileContractError(
            f"{path} unit inventory does not match its Cargo message log"
        )
    digest = hashlib.sha256(
        json.dumps(
            inventory, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode("utf-8")
    ).hexdigest()
    if digest != result.get("unit_inventory_sha256"):
        raise ProfileContractError(f"{path} compile-unit inventory digest is invalid")
    if _require_int(result.get("fresh_units"), f"{path}.result.fresh_units") != fresh_units:
        raise ProfileContractError(f"{path} fresh-unit count is invalid")
    if _require_int(
        result.get("compiled_units"), f"{path}.result.compiled_units"
    ) != compiled_units:
        raise ProfileContractError(f"{path} compiled-unit count is invalid")
    target = _tree_fingerprint(
        result.get("target_final"), f"{path}.result.target_final"
    )
    source = _source_fingerprint(inputs.get("source"), f"{path}.input.source")
    manifest_tree = _source_fingerprint(
        inputs.get("manifest_tree"), f"{path}.input.manifest_tree"
    )
    control = _control_identity(inputs.get("control"), f"{path}.input.control")
    qualification = _qualification_identity(
        inputs.get("qualification"), f"{path}.input.qualification"
    )
    cargo_cache = _tree_fingerprint(
        inputs.get("cargo_cache"), f"{path}.input.cargo_cache"
    )
    if schema_version == PAIRED_SCHEMA_VERSION and cargo_cache != qualification["cargo_cache_tree"]:
        raise ProfileContractError(
            f"{path} Cargo cache differs from its reviewed qualification cache"
        )
    rustup_tree = _tree_fingerprint(
        inputs.get("rustup_tree"), f"{path}.input.rustup_tree"
    )
    execution_source = _tree_fingerprint(
        inputs.get("execution_source"), f"{path}.input.execution_source"
    )
    private_cargo_input = _tree_fingerprint(
        inputs.get("private_cargo_input"), f"{path}.input.private_cargo_input"
    )
    private_rustup_input = _tree_fingerprint(
        inputs.get("private_rustup_input"), f"{path}.input.private_rustup_input"
    )
    target_initial = _tree_fingerprint(
        inputs.get("target_initial"), f"{path}.input.target_initial"
    )
    retained_warm = (
        schema_version == PAIRED_SCHEMA_VERSION
        and inputs.get("profile_mode") == "warm"
    )
    if cargo_cache != private_cargo_input and not retained_warm:
        raise ProfileContractError(
            f"{path} private Cargo input does not match its audited cache copy"
        )
    if rustup_tree != private_rustup_input and not retained_warm:
        raise ProfileContractError(
            f"{path} private Rustup input does not match its audited toolchain copy"
        )
    revision_identity = {
        "git_revision": _require_git_sha(
            inputs.get("git_revision"), f"{path}.input.git_revision"
        ),
        "source": source,
        "manifest_tree": manifest_tree,
        "cargo_lock_bytes": _require_int(
            inputs.get("cargo_lock_bytes"), f"{path}.input.cargo_lock_bytes", minimum=1
        ),
        "cargo_lock_sha256": _require_sha256(
            inputs.get("cargo_lock_sha256"), f"{path}.input.cargo_lock_sha256"
        ),
    }
    started = _require_int(result.get("started_at_unix_ns"), f"{path}.started_at_unix_ns")
    ended = _require_int(result.get("ended_at_unix_ns"), f"{path}.ended_at_unix_ns")
    if ended <= started:
        raise ProfileContractError(f"{path} timestamps are not increasing")
    if schema_version == PAIRED_SCHEMA_VERSION:
        host = _strict_host(inputs.get("host"), f"{path}.input.host")
        selected_env = _strict_selected_env(
            inputs.get("selected_env"), f"{path}.input.selected_env"
        )
        toolchain = _strict_toolchain(
            inputs.get("toolchain"), f"{path}.input.toolchain"
        )
        pair = _paired_metadata(report.get("pair"), path, f"{path}.pair")
        if _require_int(inputs.get("jobs"), f"{path}.input.jobs", minimum=1) != 1:
            raise ProfileContractError(f"{path}.input.jobs must be 1 for paired capture")
        if result.get("platform") != host["platform"]:
            raise ProfileContractError(
                f"{path}.result.platform must equal the authenticated host platform"
            )
        if result.get("max_rss_unit") != "KiB" or result.get("max_rss_raw_before") != 0:
            raise ProfileContractError(
                f"{path}.result RSS fields do not match the Linux paired contract"
            )
        for tool_name in ("cargo", "rustc"):
            version = toolchain[tool_name]["version"]
            first_line = version.splitlines()[0].split()
            if len(first_line) < 2 or first_line[0] != tool_name or first_line[1] != REQUIRED_RUST_RELEASE:
                raise ProfileContractError(
                    f"{path}.input.toolchain.{tool_name}.version is not Rust {REQUIRED_RUST_RELEASE}"
                )
        if not inventory:
            raise ProfileContractError(f"{path} paired compiler-unit inventory is empty")
        if mode == "cold" and (fresh_units != 0 or compiled_units != len(inventory)):
            raise ProfileContractError(
                f"{path} cold capture must compile every compiler unit"
            )
        if mode == "warm" and (fresh_units != len(inventory) or compiled_units != 0):
            raise ProfileContractError(
                f"{path} warm capture must reuse every compiler unit"
            )
    else:
        host = _require_dict(inputs.get("host"), f"{path}.input.host")
        selected_env = _require_dict(
            inputs.get("selected_env"), f"{path}.input.selected_env"
        )
        toolchain = _require_dict(
            inputs.get("toolchain"), f"{path}.input.toolchain"
        )
        pair = None
    return {
        "path": str(path),
        "sha256": hashlib.sha256(raw).hexdigest(),
        "bytes": len(raw),
        "file_identity": report_file_identity,
        "message_log_bytes": message_size,
        "message_log_sha256": message_digest,
        "message_log_path": str(message_path),
        "message_log_identity": message_identity,
        "stderr_log_path": str(stderr_path) if stderr_path is not None else None,
        "schema_version": schema_version,
        "lane": lane,
        "mode": mode,
        "started_at_unix_ns": started,
        "ended_at_unix_ns": ended,
        "compile_units": len(inventory),
        "compiled_units": compiled_units,
        "fresh_units": fresh_units,
        "unit_inventory_sha256": digest,
        "elapsed_ns": _require_int(result.get("elapsed_ns"), f"{path}.elapsed_ns", minimum=1),
        "child_cpu_seconds": _require_number(
            result.get("user_cpu_seconds"), f"{path}.user_cpu_seconds"
        )
        + _require_number(result.get("system_cpu_seconds"), f"{path}.system_cpu_seconds"),
        "peak_rss_bytes": _rss_bytes(result, f"{path}.result"),
        "target_bytes": _require_int(
            target.get("bytes"), f"{path}.target_final.bytes"
        ),
        "target_initial": target_initial,
        "target_final": target,
        "input_sha256": input_digest,
        "package_id_source_root": package_id_source_root,
        "pair": pair,
        "qualification": qualification,
        "revision_identity": revision_identity,
        "identity": {
            "cargo_args": inputs.get("cargo_args"),
            "cargo_cache": cargo_cache,
            "cargo_lock_bytes": revision_identity["cargo_lock_bytes"],
            "cargo_lock_sha256": revision_identity["cargo_lock_sha256"],
            "control": control,
            "execution_source": execution_source,
            "host": host,
            "jobs": _require_int(inputs.get("jobs"), f"{path}.input.jobs", minimum=1),
            "manifest_tree": manifest_tree,
            "path": _require_string(
                inputs.get("path"), f"{path}.input.path", maximum=65_536
            ),
            "private_cargo_input": private_cargo_input,
            "private_rustup_input": private_rustup_input,
            "qualification": qualification,
            "required_rust_release": inputs.get("required_rust_release"),
            "rustup_tree": rustup_tree,
            "selected_env": selected_env,
            "toolchain": toolchain,
        },
    }


def _declared_schema(path: Path) -> int:
    raw = _stable_regular_bytes(
        path,
        f"profile report {path}",
        maximum_bytes=MAX_PROFILE_REPORT_BYTES,
        reject_hardlinks=True,
    )
    document = _require_dict(_strict_json(raw, str(path)), str(path))
    schema = document.get("schema_version")
    if schema not in (SCHEMA_VERSION, PAIRED_SCHEMA_VERSION):
        raise ProfileContractError(f"{path} uses an unsupported profile schema")
    return schema


def _median(values: Iterable[float | int]) -> float:
    try:
        result = float(statistics.median(values))
    except OverflowError as error:
        raise ProfileContractError("profile metric exceeds the finite report domain") from error
    if not math.isfinite(result):
        raise ProfileContractError("profile metric exceeds the finite report domain")
    return result


def _percent_change(baseline: float, candidate: float) -> float | None:
    if baseline == 0:
        return 0.0 if candidate == 0 else None
    result = (candidate - baseline) * 100.0 / baseline
    return result if math.isfinite(result) else None


def _validate_order(
    baseline: list[dict[str, Any]], candidate: list[dict[str, Any]]
) -> None:
    baseline_ids = {id(run) for run in baseline}
    ordered = sorted(
        baseline + candidate, key=lambda run: run["started_at_unix_ns"]
    )
    for previous, current in zip(ordered, ordered[1:]):
        if current["started_at_unix_ns"] < previous["ended_at_unix_ns"]:
            raise ProfileContractError(
                "global profile captures overlap on the qualification host"
            )

    expected: list[tuple[str, int, str, str]] = []
    for lane in REQUIRED_LANES:
        for repetition in range(REPETITIONS_PER_MODE):
            for mode in REQUIRED_MODES:
                expected.extend(
                    (
                        (lane, repetition, mode, "baseline"),
                        (lane, repetition, mode, "candidate"),
                    )
                )
    if len(ordered) != len(expected):
        raise ProfileContractError(
            f"global profile sequence requires exactly {len(expected)} captures"
        )

    paired_runs: dict[tuple[str, str, int], dict[str, dict[str, Any]]] = {}
    for position, (run, slot) in enumerate(zip(ordered, expected), start=1):
        lane, repetition, mode, revision = slot
        actual_revision = "baseline" if id(run) in baseline_ids else "candidate"
        if actual_revision != revision:
            raise ProfileContractError(
                f"global capture {position} must be {revision} in the "
                "baseline-first pair order"
            )
        if run["lane"] != lane or run["mode"] != mode:
            raise ProfileContractError(
                f"global capture {position} must be {lane} repetition "
                f"{repetition + 1} {mode}"
            )
        paired_runs.setdefault((revision, lane, repetition), {})[mode] = run

    empty_target = {
        "bytes": 0,
        "files": 0,
        "records": 0,
        "sha256": EMPTY_TREE_SHA256,
    }
    for (revision, lane, repetition), pair in paired_runs.items():
        cold = pair["cold"]
        warm = pair["warm"]
        if cold["target_initial"] != empty_target:
            raise ProfileContractError(
                f"{revision} {lane} repetition {repetition + 1} cold target "
                "is not empty"
            )
        if warm["target_initial"] != cold["target_final"]:
            raise ProfileContractError(
                f"{revision} {lane} repetition {repetition + 1} warm target "
                "does not match the cold final target"
            )


def _validated_receipt_document(value: Any, label: str) -> dict[str, Any]:
    receipt = _require_dict(value, label)
    fields = {
        "cold_capture_id",
        "cold_final",
        "cold_input_sha256",
        "cold_ordinal",
        "lane",
        "pair_id",
        "repetition",
        "revision_role",
        "schema",
        "session_id",
        "state_root_identity",
        "target_root_identity",
        "warm_capture_id",
        "warm_ordinal",
    }
    _require_exact_fields(receipt, fields, label)
    if receipt.get("schema") != COLD_RECEIPT_SCHEMA:
        raise ProfileContractError(f"{label}.schema is invalid")
    role = receipt.get("revision_role")
    if role not in ("baseline", "candidate"):
        raise ProfileContractError(f"{label}.revision_role is invalid")
    lane = receipt.get("lane")
    if lane not in REQUIRED_LANES:
        raise ProfileContractError(f"{label}.lane is invalid")
    return {
        "schema": COLD_RECEIPT_SCHEMA,
        "session_id": _require_sha256(
            receipt.get("session_id"), f"{label}.session_id"
        ),
        "pair_id": _require_sha256(receipt.get("pair_id"), f"{label}.pair_id"),
        "revision_role": role,
        "lane": lane,
        "repetition": _require_int(
            receipt.get("repetition"), f"{label}.repetition", minimum=1
        ),
        "cold_capture_id": _require_sha256(
            receipt.get("cold_capture_id"), f"{label}.cold_capture_id"
        ),
        "warm_capture_id": _require_sha256(
            receipt.get("warm_capture_id"), f"{label}.warm_capture_id"
        ),
        "cold_ordinal": _require_int(
            receipt.get("cold_ordinal"), f"{label}.cold_ordinal", minimum=1
        ),
        "warm_ordinal": _require_int(
            receipt.get("warm_ordinal"), f"{label}.warm_ordinal", minimum=1
        ),
        "state_root_identity": _inode_identity(
            receipt.get("state_root_identity"), f"{label}.state_root_identity"
        ),
        "target_root_identity": _inode_identity(
            receipt.get("target_root_identity"), f"{label}.target_root_identity"
        ),
        "cold_input_sha256": _require_sha256(
            receipt.get("cold_input_sha256"), f"{label}.cold_input_sha256"
        ),
        "cold_final": _continuation(
            receipt.get("cold_final"), f"{label}.cold_final"
        ),
    }


def _paired_schedule() -> list[tuple[str, int, str, str]]:
    schedule: list[tuple[str, int, str, str]] = []
    for lane in REQUIRED_LANES:
        for repetition in range(1, REPETITIONS_PER_MODE + 1):
            schedule.extend(
                (
                    (lane, repetition, "cold", "baseline"),
                    (lane, repetition, "cold", "candidate"),
                    (lane, repetition, "warm", "baseline"),
                    (lane, repetition, "warm", "candidate"),
                )
            )
    return schedule


def _canonical_session_root(
    report_paths: Sequence[Path], session_id: str
) -> Path:
    roots: set[Path] = set()
    for report_path in report_paths:
        absolute = report_path.absolute()
        if len(absolute.parents) < 3:
            raise ProfileContractError("paired report path has no session root")
        pair_root = absolute.parent
        reports_root = pair_root.parent
        session_root = reports_root.parent
        if reports_root.name != "reports" or session_root.name != f"paired-{session_id}":
            raise ProfileContractError(
                "paired reports must reside under paired-<session-id>/reports/<pair-id>"
            )
        try:
            for directory, label in (
                (session_root, "paired session root"),
                (reports_root, "paired reports root"),
                (pair_root, "paired pair-report root"),
            ):
                metadata = directory.lstat()
                if not stat.S_ISDIR(metadata.st_mode) or directory.is_symlink():
                    raise ProfileContractError(f"{label} must be a non-symlink directory")
                if directory.resolve(strict=True) != directory:
                    raise ProfileContractError(f"{label} must be canonical")
        except OSError as error:
            raise ProfileContractError(f"unable to authenticate paired session root: {error}") from error
        roots.add(session_root)
    if len(roots) != 1:
        raise ProfileContractError("paired reports do not share one session root")
    return next(iter(roots))


def _read_session_controls(
    session_root: Path, session_id: str
) -> tuple[dict[str, Any], bytes, tuple[int, ...], bytes, tuple[int, ...]]:
    _require_no_disqualifying_markers(session_root)
    complete_path = session_root / "session.complete.json"
    manifest_path = session_root / "reports.manifest.json"
    complete_payload, complete_identity = _stable_evidence_file(
        complete_path,
        "paired session complete marker",
        maximum_bytes=MAX_SESSION_CONTROL_BYTES,
    )
    manifest_payload, manifest_identity = _stable_evidence_file(
        manifest_path,
        "paired report manifest",
        maximum_bytes=MAX_SESSION_CONTROL_BYTES,
    )
    complete = _require_dict(
        _strict_json(complete_payload, str(complete_path)), str(complete_path)
    )
    _require_exact_fields(
        complete,
        {"manifest_bytes", "manifest_sha256", "reports", "schema", "session_id"},
        str(complete_path),
    )
    if (
        complete.get("schema") != "iroha-cargo-paired-profile-complete-v1"
        or complete.get("session_id") != session_id
        or complete.get("reports") != 48
        or complete.get("manifest_bytes") != len(manifest_payload)
        or complete.get("manifest_sha256")
        != hashlib.sha256(manifest_payload).hexdigest()
    ):
        raise ProfileContractError("paired session complete marker is invalid")
    manifest = _require_dict(
        _strict_json(manifest_payload, str(manifest_path)), str(manifest_path)
    )
    _require_exact_fields(manifest, {"members", "schema", "session_id"}, str(manifest_path))
    if (
        manifest.get("schema") != "iroha-cargo-paired-profile-report-set-v2"
        or manifest.get("session_id") != session_id
    ):
        raise ProfileContractError("paired report manifest identity is invalid")
    for payload, label in (
        (complete_payload, str(complete_path)),
        (manifest_payload, str(manifest_path)),
    ):
        document = _strict_json(payload, label)
        if payload != json.dumps(
            document, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode("utf-8"):
            raise ProfileContractError(f"{label} must be compact canonical JSON")
    return (
        manifest,
        complete_payload,
        complete_identity,
        manifest_payload,
        manifest_identity,
    )


def _require_no_disqualifying_markers(session_root: Path) -> None:
    for forbidden in ("session.failed.json", "session.unusable.json"):
        path = session_root / forbidden
        if path.is_symlink() or path.exists():
            raise ProfileContractError(
                f"paired session contains disqualifying marker {forbidden}"
            )


def _validate_session_manifest(
    session_root: Path,
    ordered: list[dict[str, Any]],
    manifest: dict[str, Any],
) -> list[tuple[Path, str, int, str, tuple[int, ...]]]:
    rows = manifest.get("members")
    if not isinstance(rows, list) or len(rows) != 193:
        raise ProfileContractError("paired report manifest requires exactly 193 members")
    expected_paths: dict[str, str] = {"session.marker.json": "session_marker"}
    pair_directories: dict[Path, set[str]] = {}
    for run in ordered:
        path = Path(run["path"]).absolute()
        try:
            relative = path.relative_to(session_root).as_posix()
        except ValueError as error:
            raise ProfileContractError("paired report escaped its session root") from error
        message_path = Path(run["message_log_path"]).absolute()
        stderr_path = Path(run["stderr_log_path"]).absolute()
        for member_path, kind in (
            (path, "profile_report"),
            (message_path, "cargo_messages"),
            (stderr_path, "cargo_stderr"),
        ):
            try:
                member_relative = member_path.relative_to(session_root).as_posix()
            except ValueError as error:
                raise ProfileContractError(
                    f"paired {kind} escaped its session root"
                ) from error
            if member_relative in expected_paths:
                raise ProfileContractError(
                    f"paired manifest reuses member path {member_relative}"
                )
            expected_paths[member_relative] = kind
            pair_directories.setdefault(member_path.parent, set()).add(member_path.name)
        pair_id = run["pair"]["pair_id"]
        pair_root = path.parent
        marker = pair_root / "pair.marker.json"
        receipt = Path(run["pair"]["receipt_path"])
        for member_path, kind in (
            (marker, "pair_marker"),
            (receipt, "cold_final_receipt"),
        ):
            member_relative = member_path.relative_to(session_root).as_posix()
            existing = expected_paths.get(member_relative)
            if existing is not None and existing != kind:
                raise ProfileContractError(
                    f"paired manifest path {member_relative} has conflicting kinds"
                )
            expected_paths[member_relative] = kind
            pair_directories.setdefault(pair_root, set()).add(member_path.name)
        if pair_root.name != pair_id:
            raise ProfileContractError("paired report directory does not match pair ID")
    if len(expected_paths) != 193:
        raise ProfileContractError("paired evidence does not derive exactly 193 members")
    reports_root = session_root / "reports"
    try:
        actual_pair_roots = {path for path in reports_root.iterdir()}
    except OSError as error:
        raise ProfileContractError(f"unable to enumerate paired reports: {error}") from error
    if actual_pair_roots != set(pair_directories):
        raise ProfileContractError("paired reports root has an unexpected pair directory")
    for pair_root, expected_names in pair_directories.items():
        try:
            actual_names = {path.name for path in pair_root.iterdir()}
        except OSError as error:
            raise ProfileContractError(
                f"unable to enumerate pair evidence {pair_root}: {error}"
            ) from error
        if actual_names != expected_names:
            raise ProfileContractError(
                f"pair evidence directory {pair_root} has unexpected members"
            )
    validated: list[dict[str, Any]] = []
    for index, raw_row in enumerate(rows, start=1):
        row = _require_dict(raw_row, f"paired report manifest row {index}")
        _require_exact_fields(
            row, {"bytes", "kind", "path", "sha256"},
            f"paired report manifest row {index}"
        )
        name = _require_string(
            row.get("path"), f"paired report manifest row {index}.path", maximum=4096
        )
        relative = PurePosixPath(name)
        if (
            relative.is_absolute()
            or name != relative.as_posix()
            or any(part in ("", ".", "..") for part in relative.parts)
            or "\\" in name
        ):
            raise ProfileContractError(
                f"paired report manifest row {index}.path is not normalized relative"
            )
        validated.append(
            {
                "bytes": _require_int(
                    row.get("bytes"), f"paired report manifest row {index}.bytes"
                ),
                "kind": _require_string(
                    row.get("kind"), f"paired report manifest row {index}.kind",
                    maximum=64,
                ),
                "path": name,
                "sha256": _require_sha256(
                    row.get("sha256"), f"paired report manifest row {index}.sha256"
                ),
            }
        )
    if [row["path"] for row in validated] != sorted(expected_paths):
        raise ProfileContractError(
            "paired report manifest is not the exact path-sorted member inventory"
        )
    observed: list[tuple[Path, str, int, str, tuple[int, ...]]] = []
    for row in validated:
        expected_kind = expected_paths.get(row["path"])
        if expected_kind is None or row["kind"] != expected_kind:
            raise ProfileContractError(
                f"paired manifest member {row['path']} has the wrong kind"
            )
        path = session_root / PurePosixPath(row["path"])
        size, digest, identity = _stream_regular_digest(
            path,
            f"paired manifest member {row['path']}",
            maximum_bytes=MANIFEST_MEMBER_MAX_BYTES[expected_kind],
        )
        if size != row["bytes"] or digest != row["sha256"]:
            raise ProfileContractError(
                f"paired manifest member {row['path']} authentication failed"
            )
        observed.append((path, expected_kind, size, digest, identity))
    return observed


def _canonical_marker(path: Path, label: str, *, maximum_bytes: int) -> dict[str, Any]:
    payload, _ = _stable_evidence_file(path, label, maximum_bytes=maximum_bytes)
    marker = _require_dict(_strict_json(payload, label), label)
    if payload != json.dumps(
        marker, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8"):
        raise ProfileContractError(f"{label} must be compact canonical JSON")
    return marker


def _validate_manifest_markers(
    session_root: Path, session_id: str, ordered: list[dict[str, Any]]
) -> None:
    marker_path = session_root / "session.marker.json"
    marker = _canonical_marker(
        marker_path, "paired session marker", maximum_bytes=MAX_SESSION_CONTROL_BYTES
    )
    if (
        marker.get("schema") != "iroha-cargo-paired-profile-session-v1"
        or marker.get("session_id") != session_id
    ):
        raise ProfileContractError("paired session marker identity is invalid")
    schedule = marker.get("schedule")
    if not isinstance(schedule, list) or len(schedule) != 48:
        raise ProfileContractError("paired session marker requires the exact 48-slot schedule")
    expected_schedule = []
    for run in ordered:
        pair = run["pair"]
        expected_schedule.append(
            {
                "capture_id": pair["capture_id"],
                "lane": pair["lane"],
                "mate_capture_id": pair["mate_capture_id"],
                "mate_ordinal": pair["mate_ordinal"],
                "mode": pair["mode"],
                "ordinal": pair["session_ordinal"],
                "pair_id": pair["pair_id"],
                "repetition": pair["repetition"],
                "revision_role": pair["revision_role"],
            }
        )
    for index, (actual, expected) in enumerate(
        zip(schedule, expected_schedule), start=1
    ):
        row = _require_dict(actual, f"paired session marker schedule row {index}")
        _require_exact_fields(row, set(expected), f"paired session marker schedule row {index}")
        if row != expected:
            raise ProfileContractError(
                f"paired session marker schedule row {index} differs from reports"
            )

    groups: dict[str, list[dict[str, Any]]] = {}
    for run in ordered:
        groups.setdefault(run["pair"]["pair_id"], []).append(run)
    for pair_id, members in groups.items():
        cold = next(run for run in members if run["mode"] == "cold")
        warm = next(run for run in members if run["mode"] == "warm")
        pair = cold["pair"]
        pair_path = Path(cold["path"]).parent / "pair.marker.json"
        pair_marker = _canonical_marker(
            pair_path, f"pair {pair_id} marker", maximum_bytes=MAX_SESSION_CONTROL_BYTES
        )
        expected = {
            "schema": PAIR_SCHEMA,
            "session_id": session_id,
            "pair_id": pair_id,
            "revision_role": pair["revision_role"],
            "lane": pair["lane"],
            "repetition": pair["repetition"],
            "cold_capture_id": pair["capture_id"],
            "warm_capture_id": warm["pair"]["capture_id"],
            "cold_ordinal": pair["session_ordinal"],
            "warm_ordinal": warm["pair"]["session_ordinal"],
            "state_root_identity": pair["state_root_identity"],
            "target_root_identity": pair["target_root_identity"],
            "package_id_source_root": cold["package_id_source_root"],
        }
        mismatched = [
            field for field, value in expected.items() if pair_marker.get(field) != value
        ]
        if mismatched:
            raise ProfileContractError(
                f"pair {pair_id} marker differs from reports: {', '.join(mismatched)}"
            )


def _recheck_paired_evidence(guard: dict[str, Any]) -> None:
    session_root = guard["session_root"]
    _recheck_evidence_file(
        session_root / "session.complete.json",
        "paired session complete marker",
        guard["complete_payload"],
        guard["complete_identity"],
    )
    _recheck_evidence_file(
        session_root / "reports.manifest.json",
        "paired report manifest",
        guard["manifest_payload"],
        guard["manifest_identity"],
    )
    for path, kind, expected_size, expected_digest, expected_identity in guard[
        "members"
    ]:
        size, digest, identity = _stream_regular_digest(
            path,
            f"paired manifest member {path}",
            maximum_bytes=MANIFEST_MEMBER_MAX_BYTES[kind],
        )
        if (
            size != expected_size
            or digest != expected_digest
            or identity != expected_identity
        ):
            raise ProfileContractError(
                f"paired manifest member {path} changed during comparison"
            )
    _require_no_disqualifying_markers(session_root)


def _validate_paired_contract(
    baseline: list[dict[str, Any]], candidate: list[dict[str, Any]]
) -> tuple[str, dict[str, Any]]:
    baseline_ids = {id(run) for run in baseline}
    runs = baseline + candidate
    if len(runs) != len(_paired_schedule()):
        raise ProfileContractError("paired profile session requires exactly 48 captures")
    session_ids = {run["pair"]["session_id"] for run in runs}
    if len(session_ids) != 1:
        raise ProfileContractError("paired reports mix multiple session IDs")
    session_id = next(iter(session_ids))
    session_root = _canonical_session_root(
        [Path(run["path"]) for run in runs], session_id
    )
    (
        session_manifest,
        complete_payload,
        complete_identity,
        manifest_payload,
        manifest_identity,
    ) = _read_session_controls(session_root, session_id)
    capture_ids = [run["pair"]["capture_id"] for run in runs]
    if len(set(capture_ids)) != len(capture_ids):
        raise ProfileContractError("paired reports reuse a capture ID")
    ordinals = [run["pair"]["session_ordinal"] for run in runs]
    expected_ordinals = list(range(1, len(runs) + 1))
    if sorted(ordinals) != expected_ordinals:
        raise ProfileContractError("paired session ordinals must be exactly 1 through 48")

    ordered = sorted(runs, key=lambda run: run["pair"]["session_ordinal"])
    timestamp_order = sorted(runs, key=lambda run: run["started_at_unix_ns"])
    if [id(run) for run in ordered] != [id(run) for run in timestamp_order]:
        raise ProfileContractError("paired session ordinals do not match capture time order")
    for previous, current in zip(ordered, ordered[1:]):
        if current["started_at_unix_ns"] < previous["ended_at_unix_ns"]:
            raise ProfileContractError(
                "global paired profile captures overlap on the qualification host"
            )

    schedule = _paired_schedule()
    for ordinal, (run, expected) in enumerate(zip(ordered, schedule), start=1):
        lane, repetition, mode, role = expected
        pair = run["pair"]
        actual_role = "baseline" if id(run) in baseline_ids else "candidate"
        if pair["session_ordinal"] != ordinal:
            raise ProfileContractError(f"paired capture {ordinal} has the wrong ordinal")
        if actual_role != role or pair["revision_role"] != role:
            raise ProfileContractError(f"paired capture {ordinal} must be {role}")
        if (
            run["lane"] != lane
            or run["mode"] != mode
            or pair["lane"] != lane
            or pair["mode"] != mode
            or pair["repetition"] != repetition
        ):
            raise ProfileContractError(
                f"paired capture {ordinal} must be {lane} repetition "
                f"{repetition} {mode}"
            )
        expected_pair_id = _derived_pair_id(session_id, role, lane, repetition)
        if pair["pair_id"] != expected_pair_id:
            raise ProfileContractError(
                f"paired capture {ordinal} has a non-derived pair ID"
            )
        expected_capture_id = _derived_capture_id(
            session_id, expected_pair_id, mode, ordinal
        )
        if pair["capture_id"] != expected_capture_id:
            raise ProfileContractError(
                f"paired capture {ordinal} has a non-derived capture ID"
            )

    groups: dict[str, list[dict[str, Any]]] = {}
    for run in runs:
        groups.setdefault(run["pair"]["pair_id"], []).append(run)
    if len(groups) != len(REQUIRED_LANES) * REPETITIONS_PER_MODE * 2:
        raise ProfileContractError("paired session must contain exactly 24 pair IDs")
    empty_target = {
        "bytes": 0,
        "files": 0,
        "records": 0,
        "sha256": EMPTY_TREE_SHA256,
    }
    for pair_id, members in groups.items():
        if len(members) != 2:
            raise ProfileContractError(f"pair {pair_id} must contain one cold and one warm")
        by_mode = {run["mode"]: run for run in members}
        if set(by_mode) != set(REQUIRED_MODES):
            raise ProfileContractError(f"pair {pair_id} must contain one cold and one warm")
        cold = by_mode["cold"]
        warm = by_mode["warm"]
        cold_pair = cold["pair"]
        warm_pair = warm["pair"]
        if Path(cold["path"]).parent != Path(warm["path"]).parent:
            raise ProfileContractError(
                f"pair {pair_id} reports are not adjacent to one receipt"
            )
        if Path(cold["path"]).parent.name != pair_id:
            raise ProfileContractError(
                f"pair {pair_id} reports are not stored under their pair ID"
            )
        expected_source_root = (
            session_root / "continuations" / pair_id / "state" / "source"
        ).as_posix()
        if (
            cold["package_id_source_root"] != expected_source_root
            or warm["package_id_source_root"] != expected_source_root
        ):
            raise ProfileContractError(
                f"pair {pair_id} package-ID source root is not its retained source"
            )
        common = ("session_id", "revision_role", "lane", "repetition", "pair_id")
        if any(cold_pair[field] != warm_pair[field] for field in common):
            raise ProfileContractError(f"pair {pair_id} metadata differs between mates")
        if cold["package_id_source_root"] != warm["package_id_source_root"]:
            raise ProfileContractError(
                f"pair {pair_id} package-ID source root differs between mates"
            )
        if (
            cold_pair["mate_capture_id"] != warm_pair["capture_id"]
            or warm_pair["mate_capture_id"] != cold_pair["capture_id"]
            or cold_pair["mate_ordinal"] != warm_pair["session_ordinal"]
            or warm_pair["mate_ordinal"] != cold_pair["session_ordinal"]
        ):
            raise ProfileContractError(f"pair {pair_id} mate links are not reciprocal")
        if (
            cold_pair["state_root_identity"] != warm_pair["state_root_identity"]
            or cold_pair["target_root_identity"]
            != warm_pair["target_root_identity"]
        ):
            raise ProfileContractError(f"pair {pair_id} retained inode identity drifted")
        if (
            cold_pair["cold_final_receipt"] != warm_pair["cold_final_receipt"]
            or cold_pair["receipt_payload"] != warm_pair["receipt_payload"]
            or cold_pair["receipt_identity"] != warm_pair["receipt_identity"]
            or cold_pair["receipt_path"] != warm_pair["receipt_path"]
        ):
            raise ProfileContractError(f"pair {pair_id} receipt bytes differ between mates")
        receipt = _validated_receipt_document(
            cold_pair["receipt"], f"pair {pair_id} cold-final receipt"
        )
        receipt_bindings = {
            "session_id": session_id,
            "pair_id": pair_id,
            "revision_role": cold_pair["revision_role"],
            "lane": cold_pair["lane"],
            "repetition": cold_pair["repetition"],
            "cold_capture_id": cold_pair["capture_id"],
            "warm_capture_id": warm_pair["capture_id"],
            "cold_ordinal": cold_pair["session_ordinal"],
            "warm_ordinal": warm_pair["session_ordinal"],
            "state_root_identity": cold_pair["state_root_identity"],
            "target_root_identity": cold_pair["target_root_identity"],
            "cold_input_sha256": cold["input_sha256"],
        }
        mismatched = [
            field
            for field, expected in receipt_bindings.items()
            if receipt.get(field) != expected
        ]
        if mismatched:
            raise ProfileContractError(
                f"pair {pair_id} receipt binding differs: {', '.join(mismatched)}"
            )
        if warm_pair["warm_initial"] != receipt["cold_final"]:
            raise ProfileContractError(
                f"pair {pair_id} warm initial state differs from cold final receipt"
            )
        if cold["target_initial"] != empty_target:
            raise ProfileContractError(f"pair {pair_id} cold target is not empty")
        if receipt["cold_final"]["execution_source"] != cold["identity"]["execution_source"]:
            raise ProfileContractError(f"pair {pair_id} execution source drifted")
        if receipt["cold_final"]["execution_source"] != warm["identity"]["execution_source"]:
            raise ProfileContractError(f"pair {pair_id} warm execution source drifted")
        if (
            warm_pair["warm_initial"]["cargo_cache"]
            != warm["identity"]["private_cargo_input"]
        ):
            raise ProfileContractError(f"pair {pair_id} warm Cargo cache is not retained")
        if (
            warm_pair["warm_initial"]["rustup"]
            != warm["identity"]["private_rustup_input"]
        ):
            raise ProfileContractError(f"pair {pair_id} warm Rustup tree is not retained")
        if receipt["cold_final"]["target"] != cold["target_final"]:
            raise ProfileContractError(f"pair {pair_id} receipt target is not cold final")
        if warm_pair["warm_initial"]["target"] != warm["target_initial"]:
            raise ProfileContractError(f"pair {pair_id} warm report target is not retained")
        receipt_payload, receipt_identity = _stable_evidence_file(
            cold_pair["receipt_path"],
            f"pair {pair_id} cold-final receipt",
            maximum_bytes=MAX_RECEIPT_BYTES,
        )
        if (
            receipt_payload != cold_pair["receipt_payload"]
            or receipt_identity != cold_pair["receipt_identity"]
        ):
            raise ProfileContractError(
                f"pair {pair_id} cold-final receipt changed during comparison"
            )
    manifest_members = _validate_session_manifest(
        session_root, ordered, session_manifest
    )
    _validate_manifest_markers(session_root, session_id, ordered)
    _recheck_evidence_file(
        session_root / "session.complete.json",
        "paired session complete marker",
        complete_payload,
        complete_identity,
    )
    _recheck_evidence_file(
        session_root / "reports.manifest.json",
        "paired report manifest",
        manifest_payload,
        manifest_identity,
    )
    for run in ordered:
        path = Path(run["path"])
        payload, identity = _stable_evidence_file(
            path,
            f"profile report {path}",
            maximum_bytes=MAX_PROFILE_REPORT_BYTES,
        )
        if (
            identity != run["file_identity"]
            or len(payload) != run["bytes"]
            or hashlib.sha256(payload).hexdigest() != run["sha256"]
        ):
            raise ProfileContractError(
                f"profile report {path} changed during comparison"
            )
        message_path = Path(run["message_log_path"])
        message_size, message_digest, message_identity = _stream_regular_digest(
            message_path,
            f"Cargo message log {message_path}",
            maximum_bytes=MAX_MESSAGE_LOG_BYTES,
        )
        if (
            message_identity != run["message_log_identity"]
            or message_size != run["message_log_bytes"]
            or message_digest != run["message_log_sha256"]
        ):
            raise ProfileContractError(
                f"Cargo message log {message_path} changed during comparison"
            )
    guard = {
        "session_root": session_root,
        "complete_payload": complete_payload,
        "complete_identity": complete_identity,
        "manifest_payload": manifest_payload,
        "manifest_identity": manifest_identity,
        "members": manifest_members,
    }
    _recheck_paired_evidence(guard)
    return session_id, guard


def compare(
    baseline_paths: Sequence[Path],
    candidate_paths: Sequence[Path],
    *,
    max_regression_percent: float = DEFAULT_MAX_REGRESSION_PERCENT,
) -> dict[str, Any]:
    if (
        isinstance(max_regression_percent, bool)
        or not isinstance(max_regression_percent, (int, float))
        or not math.isfinite(float(max_regression_percent))
        or max_regression_percent < 0
    ):
        raise ProfileContractError(
            "max regression percent must be finite and non-negative"
        )
    if len(baseline_paths) != EXPECTED_REPORTS_PER_REVISION:
        raise ProfileContractError("baseline requires exactly 24 profile reports")
    if len(candidate_paths) != EXPECTED_REPORTS_PER_REVISION:
        raise ProfileContractError("candidate requires exactly 24 profile reports")
    declared_schemas = {
        _declared_schema(path) for path in (*baseline_paths, *candidate_paths)
    }
    if len(declared_schemas) != 1:
        raise ProfileContractError("profile comparison cannot mix report schemas")
    baseline = [load_profile(path) for path in baseline_paths]
    candidate = [load_profile(path) for path in candidate_paths]
    schema_versions = {run["schema_version"] for run in baseline + candidate}
    if len(schema_versions) != 1:
        raise ProfileContractError("profile comparison cannot mix report schemas")
    profile_schema_version = next(iter(schema_versions))
    findings: list[dict[str, Any]] = []
    for revision, runs in (("baseline", baseline), ("candidate", candidate)):
        revision_identities = {
            json.dumps(
                run["revision_identity"], sort_keys=True, separators=(",", ":")
            )
            for run in runs
        }
        if len(revision_identities) != 1:
            raise ProfileContractError(
                f"{revision} reports do not share one revision-matched source, manifest, and lock"
            )
        comparable_fields = [
            "cargo_cache",
            "control",
            "execution_source",
            "host",
            "jobs",
            "path",
            "qualification",
            "required_rust_release",
            "rustup_tree",
            "selected_env",
            "toolchain",
        ]
        if profile_schema_version == SCHEMA_VERSION:
            comparable_fields.extend(
                ("private_cargo_input", "private_rustup_input")
            )
        revision_comparison_identities = {
            json.dumps(
                {field: run["identity"].get(field) for field in comparable_fields},
                sort_keys=True,
                separators=(",", ":"),
            )
            for run in runs
        }
        if len(revision_comparison_identities) != 1:
            raise ProfileContractError(
                f"{revision} reports do not share one complete audited input identity"
            )
        for lane in REQUIRED_LANES:
            selected = [run for run in runs if run["lane"] == lane]
            for mode in REQUIRED_MODES:
                mode_runs = [run for run in selected if run["mode"] == mode]
                if len(mode_runs) != REPETITIONS_PER_MODE:
                    raise ProfileContractError(
                        f"{revision} {lane} requires exactly {REPETITIONS_PER_MODE} {mode} runs"
                    )
                inventory_digests = {
                    run["unit_inventory_sha256"] for run in mode_runs
                }
                if len(inventory_digests) != 1:
                    raise ProfileContractError(
                        f"{revision} {lane} {mode} compile-unit inventory differs"
                    )
                if profile_schema_version == PAIRED_SCHEMA_VERSION:
                    count_distributions = {
                        (
                            run["compile_units"],
                            run["compiled_units"],
                            run["fresh_units"],
                        )
                        for run in mode_runs
                    }
                    if len(count_distributions) != 1:
                        raise ProfileContractError(
                            f"{revision} {lane} {mode} compiler-unit counts differ"
                        )
            if profile_schema_version == PAIRED_SCHEMA_VERSION and len(
                {run["unit_inventory_sha256"] for run in selected}
            ) != 1:
                raise ProfileContractError(
                    f"{revision} {lane} paired cold/warm compile-unit inventory differs"
                )
            lane_identity_fields = list(comparable_fields)
            lane_identity_fields.append("cargo_args")
            identities = {
                json.dumps(
                    {field: run["identity"].get(field) for field in lane_identity_fields},
                    sort_keys=True,
                    separators=(",", ":"),
                )
                for run in selected
            }
            if len(identities) != 1:
                raise ProfileContractError(f"{revision} {lane} run identity differs")
    for lane in REQUIRED_LANES:
        base_identity = next(run["identity"] for run in baseline if run["lane"] == lane)
        candidate_identity = next(
            run["identity"] for run in candidate if run["lane"] == lane
        )
        comparable_fields = (
            "cargo_args",
            "host",
            "jobs",
            "path",
            "required_rust_release",
            "selected_env",
            "toolchain",
        )
        changed = [
            field
            for field in comparable_fields
            if base_identity.get(field) != candidate_identity.get(field)
        ]
        if changed:
            raise ProfileContractError(
                f"{lane} baseline/candidate identity differs: {', '.join(changed)}"
            )
    if profile_schema_version == PAIRED_SCHEMA_VERSION and (
        baseline[0]["identity"]["rustup_tree"]
        != candidate[0]["identity"]["rustup_tree"]
    ):
        raise ProfileContractError(
            "paired baseline/candidate shared Rustup identity differs"
        )
    if (
        baseline[0]["revision_identity"]["git_revision"]
        == candidate[0]["revision_identity"]["git_revision"]
    ):
        raise ProfileContractError(
            "baseline and candidate must use distinct Git revisions"
        )
    if profile_schema_version == SCHEMA_VERSION:
        _validate_order(baseline, candidate)
        paired_session_id = None
        paired_evidence_guard = None
    else:
        paired_session_id, paired_evidence_guard = _validate_paired_contract(
            baseline, candidate
        )
    lane_reports: list[dict[str, Any]] = []
    for lane in REQUIRED_LANES:
        mode_reports: list[dict[str, Any]] = []
        strict_improved = False
        for mode in REQUIRED_MODES:
            base_runs = [
                run for run in baseline if run["lane"] == lane and run["mode"] == mode
            ]
            candidate_runs = [
                run for run in candidate if run["lane"] == lane and run["mode"] == mode
            ]
            base_units = max(run["compile_units"] for run in base_runs)
            candidate_units = max(run["compile_units"] for run in candidate_runs)
            if candidate_units > base_units:
                findings.append(
                    {
                        "code": "compile_units.growth",
                        "lane": lane,
                        "mode": mode,
                        "baseline": base_units,
                        "candidate": candidate_units,
                    }
                )
            if candidate_units < base_units:
                strict_improved = True
            metrics: list[dict[str, Any]] = []
            qualifying_metrics = (
                METRICS
                if profile_schema_version == SCHEMA_VERSION
                else tuple(metric for metric in METRICS if metric != "peak_rss_bytes")
            )
            for metric in qualifying_metrics:
                baseline_median = _median(run[metric] for run in base_runs)
                candidate_median = _median(run[metric] for run in candidate_runs)
                percent = _percent_change(baseline_median, candidate_median)
                unbounded = percent is None
                metrics.append(
                    {
                        "metric": metric,
                        "baseline_median": baseline_median,
                        "candidate_median": candidate_median,
                        "percent_change": percent,
                        "unbounded_regression": unbounded,
                    }
                )
                if unbounded or (
                    percent is not None and percent > max_regression_percent
                ):
                    findings.append(
                        {
                            "code": "metric.regression",
                            "lane": lane,
                            "mode": mode,
                            "metric": metric,
                            "percent_change": percent,
                            "unbounded_regression": unbounded,
                            "limit_percent": max_regression_percent,
                        }
                    )
                if candidate_median < baseline_median and metric in (
                    "elapsed_ns",
                    "child_cpu_seconds",
                ):
                    strict_improved = True
            mode_reports.append(
                {
                    "mode": mode,
                    "baseline_compile_units": base_units,
                    "candidate_compile_units": candidate_units,
                    "metrics": metrics,
                }
            )
        if lane in STRICT_IMPROVEMENT_LANES and not strict_improved:
            findings.append({"code": "compiler_work.no_strict_improvement", "lane": lane})
        lane_reports.append(
            {"lane": lane, "strict_improvement": strict_improved, "modes": mode_reports}
        )
    if profile_schema_version == SCHEMA_VERSION:
        # Schema v3 authenticates each independent invocation, but it has no
        # receipt that binds one retained cold private state to its warm mate.
        findings.append(
            {
                "code": UNQUALIFIED_PAIR_RECEIPT_CODE,
                "report_schema_version": SCHEMA_VERSION,
                "reason": (
                    "schema-v3 reports do not cryptographically bind retained "
                    "cold private state to a warm capture"
                ),
            }
        )
    else:
        # Schema v4's retained-state receipt is necessary but cannot qualify a
        # same-UID build child that may transiently mutate source, tools, or
        # control inputs and restore their bytes between parent checkpoints.
        # A later schema revision can qualify only after an exact, auditable
        # kernel-enforced write policy is represented and independently checked;
        # schema v4 has no such field and is therefore unconditionally diagnostic.
        findings.append(
            {
                "code": UNQUALIFIED_KERNEL_ISOLATION_CODE,
                "report_schema_version": PAIRED_SCHEMA_VERSION,
                "reason": (
                    "schema-v4 reports do not yet carry an independently "
                    "validated kernel write-isolation proof"
                ),
            }
        )
    findings.sort(
        key=lambda item: json.dumps(
            item, sort_keys=True, separators=(",", ":"), allow_nan=False
        )
    )
    if paired_evidence_guard is not None:
        _recheck_paired_evidence(paired_evidence_guard)
    return {
        "schema_version": REPORT_SCHEMA_VERSION,
        "valid": not findings,
        "profile_schema_version": profile_schema_version,
        "paired_session_id": paired_session_id,
        "max_regression_percent": max_regression_percent,
        "required_repetitions_per_mode": REPETITIONS_PER_MODE,
        "baseline_revision_identity": baseline[0]["revision_identity"],
        "candidate_revision_identity": candidate[0]["revision_identity"],
        "baseline_reports": [
            {"path": run["path"], "sha256": run["sha256"]} for run in baseline
        ],
        "candidate_reports": [
            {"path": run["path"], "sha256": run["sha256"]} for run in candidate
        ],
        "lanes": lane_reports,
        "findings": findings,
    }


def _paired_root_from_report_path(path: Path) -> Path | None:
    absolute = path.absolute()
    if len(absolute.parents) < 3:
        return None
    pair_root = absolute.parent
    reports_root = pair_root.parent
    session_root = reports_root.parent
    if reports_root.name == "reports" and session_root.name.startswith("paired-"):
        return session_root
    return None


def _reserve_json_output(
    path: Path, input_paths: Sequence[Path]
) -> dict[str, Any] | None:
    if path == Path("-"):
        return None
    absolute = path.absolute()
    parent = absolute.parent
    try:
        parent_metadata = parent.lstat()
        if (
            not stat.S_ISDIR(parent_metadata.st_mode)
            or parent.is_symlink()
            or parent.resolve(strict=True) != parent
        ):
            raise ProfileContractError(
                "--json-out parent must be an existing canonical non-symlink directory"
            )
    except OSError as error:
        raise ProfileContractError(f"unable to validate --json-out parent: {error}") from error
    protected_roots = {
        root
        for input_path in input_paths
        if (root := _paired_root_from_report_path(input_path)) is not None
    }
    if any(
        absolute == root or root in absolute.parents for root in protected_roots
    ):
        raise ProfileContractError("--json-out must be outside every paired session root")
    if absolute in {input_path.absolute() for input_path in input_paths}:
        raise ProfileContractError("--json-out must not replace an input report")
    parent_descriptor: int | None = None
    descriptor: int | None = None
    try:
        parent_descriptor = os.open(
            parent,
            os.O_RDONLY
            | getattr(os, "O_DIRECTORY", 0)
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
        )
        descriptor = os.open(
            absolute.name,
            os.O_WRONLY
            | os.O_CREAT
            | os.O_EXCL
            | getattr(os, "O_CLOEXEC", 0)
            | getattr(os, "O_NOFOLLOW", 0),
            0o600,
            dir_fd=parent_descriptor,
        )
        metadata = os.fstat(descriptor)
        identity = _stream_identity(metadata)
        if (
            not stat.S_ISREG(metadata.st_mode)
            or metadata.st_nlink != 1
            or stat.S_IMODE(metadata.st_mode) != 0o600
        ):
            raise ProfileContractError("--json-out reservation is not a private regular file")
        named = os.stat(
            absolute.name, dir_fd=parent_descriptor, follow_symlinks=False
        )
        if _stream_identity(named) != identity:
            raise ProfileContractError("--json-out changed during reservation")
        return {
            "path": absolute,
            "name": absolute.name,
            "descriptor": descriptor,
            "parent_descriptor": parent_descriptor,
            "identity": identity,
        }
    except BaseException:
        if parent_descriptor is not None and descriptor is not None:
            try:
                named = os.stat(
                    absolute.name,
                    dir_fd=parent_descriptor,
                    follow_symlinks=False,
                )
            except OSError:
                named = None
            if named is not None and (named.st_dev, named.st_ino) == (
                os.fstat(descriptor).st_dev,
                os.fstat(descriptor).st_ino,
            ):
                os.unlink(absolute.name, dir_fd=parent_descriptor)
        if descriptor is not None:
            os.close(descriptor)
        if parent_descriptor is not None:
            os.close(parent_descriptor)
        raise


def _write_reserved_output(reservation: dict[str, Any], payload: bytes) -> None:
    descriptor = reservation["descriptor"]
    parent_descriptor = reservation["parent_descriptor"]
    name = reservation["name"]
    identity = reservation["identity"]
    named = os.stat(name, dir_fd=parent_descriptor, follow_symlinks=False)
    if _stream_identity(named) != identity or _stream_identity(os.fstat(descriptor)) != identity:
        raise ProfileContractError("--json-out changed before report publication")
    offset = 0
    while offset < len(payload):
        written = os.write(descriptor, payload[offset:])
        if written <= 0:
            raise OSError("short write to --json-out")
        offset += written
    os.fsync(descriptor)
    after = os.fstat(descriptor)
    named = os.stat(name, dir_fd=parent_descriptor, follow_symlinks=False)
    if (
        after.st_dev != identity[0]
        or after.st_ino != identity[1]
        or after.st_nlink != 1
        or after.st_size != len(payload)
        or named.st_dev != identity[0]
        or named.st_ino != identity[1]
        or named.st_nlink != 1
        or named.st_size != len(payload)
    ):
        raise ProfileContractError("--json-out changed during report publication")
    os.fsync(parent_descriptor)


def _close_reserved_output(
    reservation: dict[str, Any], *, remove_owned: bool
) -> None:
    descriptor = reservation["descriptor"]
    parent_descriptor = reservation["parent_descriptor"]
    try:
        if remove_owned:
            try:
                named = os.stat(
                    reservation["name"],
                    dir_fd=parent_descriptor,
                    follow_symlinks=False,
                )
            except FileNotFoundError:
                named = None
            if named is not None and (
                named.st_dev,
                named.st_ino,
            ) == reservation["identity"][:2]:
                os.unlink(reservation["name"], dir_fd=parent_descriptor)
                os.fsync(parent_descriptor)
    finally:
        os.close(descriptor)
        os.close(parent_descriptor)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    reservation: dict[str, Any] | None = None
    published = False
    try:
        reservation = _reserve_json_output(
            args.json_out, (*args.baseline, *args.candidate)
        )
        report = compare(
            args.baseline,
            args.candidate,
            max_regression_percent=args.max_regression_percent,
        )
        rendered = json.dumps(
            report, indent=2, sort_keys=True, allow_nan=False
        ) + "\n"
        if args.json_out == Path("-"):
            sys.stdout.write(rendered)
        else:
            assert reservation is not None
            _write_reserved_output(reservation, rendered.encode("utf-8"))
            published = True
    except (OSError, ProfileContractError, ValueError) as error:
        print(f"compare_cargo_profiles: {error}", file=sys.stderr)
        return 2
    finally:
        if reservation is not None:
            _close_reserved_output(reservation, remove_owned=not published)
    return 0 if report["valid"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
