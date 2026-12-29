#!/usr/bin/env python3
"""Evaluate compile-unit budgets from authenticated schema-v3 Cargo profiles.

This guard is deliberately execution-free.  It never invokes Cargo, rustc, or
Cargo metadata.  The measured lane must already have been run through
``profile_cargo_build.py``; this script authenticates that report's adjacent
Cargo JSON message stream and reuses it to reconstruct the unit inventory.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import stat
import sys
from pathlib import Path
from typing import Any, Iterable, Sequence


BASELINE_SCHEMA_VERSION = 3
PROFILE_SCHEMA_VERSION = 3
REPORT_SCHEMA_VERSION = 1
ARTIFACT_IDENTITY = "cargo-package-target-features-profile-v3"
REQUIRED_RUST_RELEASE = "1.93.1"
REQUIRED_PROFILE_MODE = "cold"
REQUIRED_LANES = {
    "iroha_data_model_lib": ("build", "-p", "iroha_data_model", "--lib"),
    "irohad_iroha3d": ("build", "-p", "irohad", "--bin", "iroha3d"),
    "iroha_cli_iroha": ("build", "-p", "iroha_cli", "--bin", "iroha"),
    "workspace_release": ("build", "--workspace", "--release"),
}
_SHA256_LENGTH = 64
_GIT_SHA_LENGTH = 40


class CompileUnitContractError(ValueError):
    """The baseline or one profile violates the compile-unit contract."""


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse evaluator-only command-line arguments."""

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--baseline",
        type=Path,
        default=Path("ci/compile_unit_baselines.json"),
        help="Schema-v3 reviewed compile-unit baseline contract.",
    )
    parser.add_argument(
        "--profile-report",
        action="append",
        type=Path,
        default=[],
        help=(
            "Schema-v3 profile from an actual required Cargo lane. Repeat once "
            "for each of the four lanes."
        ),
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=Path("-"),
        help="Write the deterministic evaluation report (default: stdout).",
    )
    return parser.parse_args(argv)


def canonical_json_bytes(value: Any) -> bytes:
    """Encode JSON deterministically for content authentication."""

    return json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")


def sha256_bytes(payload: bytes) -> str:
    """Return a lowercase SHA-256 digest."""

    return hashlib.sha256(payload).hexdigest()


def _require_dict(value: Any, label: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise CompileUnitContractError(f"{label} must be a JSON object")
    return value


def _require_int(value: Any, label: str, *, minimum: int = 0) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < minimum:
        raise CompileUnitContractError(f"{label} must be an integer >= {minimum}")
    return value


def _require_string(value: Any, label: str) -> str:
    if not isinstance(value, str) or not value:
        raise CompileUnitContractError(f"{label} must be a non-empty string")
    return value


def _require_review_string(value: Any, label: str) -> str:
    reviewed = _require_string(value, label)
    if len(reviewed) > 256 or any(
        ord(character) < 0x21 or ord(character) > 0x7E for character in reviewed
    ):
        raise CompileUnitContractError(
            f"{label} must be 1..256 printable non-space ASCII bytes"
        )
    return reviewed


def _require_qualification_artifact_id(value: Any, label: str) -> str:
    artifact_id = _require_string(value, label)
    if re.fullmatch(r"[1-9][0-9]{0,19}", artifact_id) is None:
        raise CompileUnitContractError(
            f"{label} must be a positive decimal artifact ID"
        )
    return artifact_id


def _require_sha256(value: Any, label: str) -> str:
    digest = _require_string(value, label)
    if len(digest) != _SHA256_LENGTH or any(
        character not in "0123456789abcdef" for character in digest
    ):
        raise CompileUnitContractError(
            f"{label} must be a lowercase 64-character SHA-256"
        )
    return digest


def _require_tree_fingerprint(value: Any, label: str) -> dict[str, Any]:
    """Validate one complete bounded-tree fingerprint object."""

    tree = _require_dict(value, label)
    if set(tree) != {"bytes", "files", "records", "sha256"}:
        raise CompileUnitContractError(f"{label} has ambiguous fields")
    return {
        "bytes": _require_int(tree.get("bytes"), f"{label}.bytes"),
        "files": _require_int(tree.get("files"), f"{label}.files"),
        "records": _require_int(tree.get("records"), f"{label}.records"),
        "sha256": _require_sha256(tree.get("sha256"), f"{label}.sha256"),
    }


def _require_git_sha(value: Any, label: str) -> str:
    revision = _require_string(value, label)
    if len(revision) != _GIT_SHA_LENGTH or any(
        character not in "0123456789abcdef" for character in revision
    ):
        raise CompileUnitContractError(
            f"{label} must be a lowercase 40-character Git commit"
        )
    return revision


def _stable_regular_bytes(path: Path, label: str) -> bytes:
    """Read one ordinary non-symlink file and reject replacement during read."""

    try:
        before = path.lstat()
        if not stat.S_ISREG(before.st_mode):
            raise CompileUnitContractError(f"{label} must be a regular file")
        payload = path.read_bytes()
        after = path.lstat()
    except OSError as error:
        raise CompileUnitContractError(f"unable to read {label}: {error}") from error
    identity_before = (
        before.st_dev,
        before.st_ino,
        before.st_mode,
        before.st_size,
        before.st_mtime_ns,
        before.st_ctime_ns,
    )
    identity_after = (
        after.st_dev,
        after.st_ino,
        after.st_mode,
        after.st_size,
        after.st_mtime_ns,
        after.st_ctime_ns,
    )
    if identity_before != identity_after or len(payload) != before.st_size:
        raise CompileUnitContractError(f"{label} changed while it was read")
    return payload


def _string_array(value: Any, label: str) -> list[str]:
    if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
        raise CompileUnitContractError(f"{label} must be a string array")
    return value


def normalized_cargo_args(value: Any, label: str) -> tuple[str, ...]:
    """Remove profiler-injected controls from one recorded Cargo command."""

    arguments = _string_array(value, label)
    controls_with_value = {"--message-format", "--jobs", "-j"}
    ignored_flags = {"--locked", "--offline", "--timings"}
    normalized: list[str] = []
    index = 0
    while index < len(arguments):
        argument = arguments[index]
        if argument in ignored_flags:
            index += 1
            continue
        if argument in controls_with_value:
            if index + 1 >= len(arguments):
                raise CompileUnitContractError(f"{label} ends with {argument}")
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


def normalized_package_id(package_id: str) -> str:
    """Retain Cargo's complete unique package identifier.

    The evaluator must not collapse distinct local/path packages solely because
    they share a name/version fragment. Candidate and baseline comparisons use
    compile-unit counts while each report authenticates its own exact inventory.
    """
    return package_id


def artifact_unit(message: dict[str, Any]) -> dict[str, Any] | None:
    """Project one Cargo compiler-artifact message into schema-v3 identity."""

    if message.get("reason") != "compiler-artifact":
        return None
    target = _require_dict(message.get("target"), "compiler-artifact.target")
    profile = _require_dict(message.get("profile"), "compiler-artifact.profile")
    package_id = _require_string(
        message.get("package_id"), "compiler-artifact.package_id"
    )
    name = _require_string(target.get("name"), "compiler-artifact.target.name")
    try:
        canonical_json_bytes(profile)
    except (TypeError, ValueError) as error:
        raise CompileUnitContractError(
            "compiler-artifact.profile is not canonical JSON"
        ) from error
    return {
        "crate_types": sorted(
            _string_array(
                target.get("crate_types"), "compiler-artifact.target.crate_types"
            )
        ),
        "features": sorted(
            _string_array(message.get("features"), "compiler-artifact.features")
        ),
        "kind": sorted(
            _string_array(target.get("kind"), "compiler-artifact.target.kind")
        ),
        "name": name,
        "package_id": normalized_package_id(package_id),
        "profile": profile,
    }


def _parse_cargo_message_lines(
    lines: Iterable[str], label: str
) -> tuple[list[dict[str, Any]], int, int]:
    """Reconstruct unique units from an already decoded Cargo JSON stream."""

    units: dict[bytes, dict[str, Any]] = {}
    freshness: dict[bytes, bool] = {}
    for line_number, line in enumerate(lines, start=1):
        if not line.strip():
            continue
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            # Cargo may forward non-JSON build-script output despite the selected
            # message format; it cannot contribute a compiler unit.
            continue
        if not isinstance(message, dict):
            continue
        try:
            unit = artifact_unit(message)
        except CompileUnitContractError as error:
            raise CompileUnitContractError(
                f"{label}:{line_number}: {error}"
            ) from error
        if unit is None:
            continue
        key = canonical_json_bytes(unit)
        units[key] = unit
        is_fresh = bool(message.get("fresh", False))
        # If a duplicate is ever reported both ways, count the unit as compiled.
        freshness[key] = freshness.get(key, True) and is_fresh
    ordered_keys = sorted(units)
    inventory = [units[key] for key in ordered_keys]
    fresh = sum(freshness[key] for key in ordered_keys)
    return inventory, fresh, len(inventory) - fresh


def parse_cargo_messages(payload: bytes, label: str) -> tuple[list[dict[str, Any]], int, int]:
    """Reconstruct unique units and fresh/compiled counts from actual Cargo JSON."""

    try:
        lines: Iterable[str] = payload.decode("utf-8").splitlines()
    except UnicodeDecodeError as error:
        raise CompileUnitContractError(f"{label} is not UTF-8") from error
    return _parse_cargo_message_lines(lines, label)


def _message_log(
    report_path: Path, result: dict[str, Any]
) -> tuple[Path, list[dict[str, Any]], int, int, int, str]:
    """Stream-authenticate and parse one potentially large Cargo JSONL log."""

    name = _require_string(result.get("message_log"), f"{report_path}.result.message_log")
    relative = Path(name)
    if relative.is_absolute() or len(relative.parts) != 1 or relative.name != name:
        raise CompileUnitContractError(
            f"{report_path}.result.message_log must name an adjacent file"
    )
    path = report_path.parent / relative
    expected_bytes = _require_int(
        result.get("message_log_bytes"), f"{report_path}.result.message_log_bytes"
    )
    expected_sha256 = _require_sha256(
        result.get("message_log_sha256"), f"{report_path}.result.message_log_sha256"
    )
    try:
        before = path.lstat()
        if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1:
            raise CompileUnitContractError(
                f"Cargo message log {path} must be a singly linked regular file"
            )
        digest = hashlib.sha256()
        observed = 0
        with path.open("rb") as source:
            def decoded_lines() -> Iterable[str]:
                nonlocal observed
                line_number = 0
                while True:
                    raw_line = source.readline(64 * 1024 * 1024 + 1)
                    if not raw_line:
                        break
                    line_number += 1
                    observed += len(raw_line)
                    if observed > expected_bytes:
                        raise CompileUnitContractError(
                            f"{report_path} Cargo message log authentication failed: "
                            "observed bytes exceed the declared length"
                        )
                    if len(raw_line) > 64 * 1024 * 1024:
                        raise CompileUnitContractError(
                            f"{path}:{line_number} exceeds the Cargo message line limit"
                        )
                    digest.update(raw_line)
                    try:
                        yield raw_line.decode("utf-8").rstrip("\r\n")
                    except UnicodeDecodeError as error:
                        raise CompileUnitContractError(
                            f"{path}:{line_number} is not UTF-8"
                        ) from error

            inventory, fresh, compiled = _parse_cargo_message_lines(
                decoded_lines(), str(path)
            )
        after = path.lstat()
    except OSError as error:
        raise CompileUnitContractError(
            f"unable to read Cargo message log {path}: {error}"
        ) from error
    fields = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    if any(getattr(before, field) != getattr(after, field) for field in fields):
        raise CompileUnitContractError(f"Cargo message log {path} changed while read")
    actual_sha256 = digest.hexdigest()
    if observed != expected_bytes or actual_sha256 != expected_sha256:
        raise CompileUnitContractError(
            f"{report_path} Cargo message log authentication failed"
        )
    return path, inventory, fresh, compiled, observed, actual_sha256


def load_profile(path: Path) -> dict[str, Any]:
    """Load and independently authenticate one actual-lane schema-v3 profile."""

    raw = _stable_regular_bytes(path, f"profile report {path}")
    try:
        document = json.loads(raw)
    except json.JSONDecodeError as error:
        raise CompileUnitContractError(f"unable to decode profile {path}: {error}") from error
    report = _require_dict(document, str(path))
    if report.get("schema_version") != PROFILE_SCHEMA_VERSION or report.get("valid") is not True:
        raise CompileUnitContractError(f"{path} must be a valid schema-v3 profile")
    inputs = _require_dict(report.get("input"), f"{path}.input")
    input_digest = _require_sha256(report.get("input_sha256"), f"{path}.input_sha256")
    if sha256_bytes(canonical_json_bytes(inputs)) != input_digest:
        raise CompileUnitContractError(f"{path}.input_sha256 is invalid")
    validation = _require_dict(
        report.get("input_validation"), f"{path}.input_validation"
    )
    if validation.get("stable") is not True or validation.get("changed_fields") != []:
        raise CompileUnitContractError(f"{path} has unstable profile inputs")
    if (
        validation.get("post_input") != inputs
        or validation.get("post_input_sha256") != input_digest
    ):
        raise CompileUnitContractError(f"{path} post-run input identity differs")
    result = _require_dict(report.get("result"), f"{path}.result")
    if result.get("returncode") != 0:
        raise CompileUnitContractError(f"{path} Cargo command did not succeed")
    if result.get("unit_identity") != ARTIFACT_IDENTITY:
        raise CompileUnitContractError(f"{path} has the wrong unit identity schema")

    lane = inputs.get("label")
    if lane not in REQUIRED_LANES:
        raise CompileUnitContractError(f"{path}.input.label is not a required lane")
    cargo_args = normalized_cargo_args(inputs.get("cargo_args"), f"{path}.input.cargo_args")
    if cargo_args != REQUIRED_LANES[lane]:
        raise CompileUnitContractError(
            f"{path}.input.cargo_args does not match lane {lane}: {cargo_args!r}"
        )
    if inputs.get("profile_mode") != REQUIRED_PROFILE_MODE:
        raise CompileUnitContractError(f"{path} must be a cold profile")
    if inputs.get("required_rust_release") != REQUIRED_RUST_RELEASE:
        raise CompileUnitContractError(
            f"{path} must use Rust {REQUIRED_RUST_RELEASE}"
        )

    (
        message_path,
        inventory,
        fresh_units,
        compiled_units,
        message_log_bytes,
        message_log_sha256,
    ) = _message_log(path, result)
    embedded_inventory = result.get("unit_inventory")
    if embedded_inventory != inventory:
        raise CompileUnitContractError(
            f"{path} unit inventory does not match its Cargo message log"
        )
    inventory_sha256 = sha256_bytes(canonical_json_bytes(inventory))
    if result.get("unit_inventory_sha256") != inventory_sha256:
        raise CompileUnitContractError(f"{path} unit inventory digest is invalid")
    if _require_int(result.get("fresh_units"), f"{path}.result.fresh_units") != fresh_units:
        raise CompileUnitContractError(f"{path} fresh-unit count is invalid")
    if (
        _require_int(
            result.get("compiled_units"), f"{path}.result.compiled_units"
        )
        != compiled_units
    ):
        raise CompileUnitContractError(f"{path} compiled-unit count is invalid")
    if fresh_units != 0:
        raise CompileUnitContractError(f"{path} cold profile contains fresh units")

    manifest_tree = _require_dict(inputs.get("manifest_tree"), f"{path}.input.manifest_tree")
    source = _require_dict(inputs.get("source"), f"{path}.input.source")
    qualification = _require_dict(
        inputs.get("qualification"), f"{path}.input.qualification"
    )
    expected_qualification_fields = {
        "artifact_id",
        "bytes",
        "cargo_cache_bundle_bytes",
        "cargo_cache_bundle_sha256",
        "cargo_cache_tree",
        "reviewed_by",
        "sha256",
    }
    if set(qualification) != expected_qualification_fields:
        raise CompileUnitContractError(
            f"{path}.input.qualification has ambiguous fields"
        )
    qualification_cache_tree = _require_dict(
        qualification.get("cargo_cache_tree"),
        f"{path}.input.qualification.cargo_cache_tree",
    )
    if set(qualification_cache_tree) != {"bytes", "files", "records", "sha256"}:
        raise CompileUnitContractError(
            f"{path}.input.qualification.cargo_cache_tree has ambiguous fields"
        )
    revision_identity = {
        "git_revision": _require_git_sha(
            inputs.get("git_revision"), f"{path}.input.git_revision"
        ),
        "source_sha256": _require_sha256(
            source.get("sha256"), f"{path}.input.source.sha256"
        ),
        "manifest_tree_sha256": _require_sha256(
            manifest_tree.get("sha256"), f"{path}.input.manifest_tree.sha256"
        ),
        "cargo_lock_sha256": _require_sha256(
            inputs.get("cargo_lock_sha256"), f"{path}.input.cargo_lock_sha256"
        ),
        "cargo_lock_bytes": _require_int(
            inputs.get("cargo_lock_bytes"), f"{path}.input.cargo_lock_bytes", minimum=1
        ),
        "qualification_sha256": _require_sha256(
            qualification.get("sha256"), f"{path}.input.qualification.sha256"
        ),
        "qualification_bytes": _require_int(
            qualification.get("bytes"),
            f"{path}.input.qualification.bytes",
            minimum=1,
        ),
        "qualification_artifact_id": _require_qualification_artifact_id(
            qualification.get("artifact_id"),
            f"{path}.input.qualification.artifact_id",
        ),
        "qualification_reviewed_by": _require_review_string(
            qualification.get("reviewed_by"),
            f"{path}.input.qualification.reviewed_by",
        ),
        "cargo_cache_bundle_sha256": _require_sha256(
            qualification.get("cargo_cache_bundle_sha256"),
            f"{path}.input.qualification.cargo_cache_bundle_sha256",
        ),
        "cargo_cache_bundle_bytes": _require_int(
            qualification.get("cargo_cache_bundle_bytes"),
            f"{path}.input.qualification.cargo_cache_bundle_bytes",
            minimum=1,
        ),
        "cargo_cache_tree_sha256": _require_sha256(
            qualification_cache_tree.get("sha256"),
            f"{path}.input.qualification.cargo_cache_tree.sha256",
        ),
        "cargo_cache_tree_bytes": _require_int(
            qualification_cache_tree.get("bytes"),
            f"{path}.input.qualification.cargo_cache_tree.bytes",
            minimum=1,
        ),
        "cargo_cache_tree_files": _require_int(
            qualification_cache_tree.get("files"),
            f"{path}.input.qualification.cargo_cache_tree.files",
            minimum=1,
        ),
        "cargo_cache_tree_records": _require_int(
            qualification_cache_tree.get("records"),
            f"{path}.input.qualification.cargo_cache_tree.records",
            minimum=1,
        ),
    }
    if revision_identity["cargo_cache_tree_records"] < (
        revision_identity["cargo_cache_tree_files"] + 2
    ):
        raise CompileUnitContractError(
            f"{path}.input.qualification.cargo_cache_tree.records is inconsistent"
        )
    rustup_tree = _require_tree_fingerprint(
        inputs.get("rustup_tree"), f"{path}.input.rustup_tree"
    )
    private_rustup = _require_tree_fingerprint(
        inputs.get("private_rustup_input"), f"{path}.input.private_rustup_input"
    )
    if private_rustup != rustup_tree:
        raise CompileUnitContractError(
            f"{path}.input.private_rustup_input differs from its caller Rustup tree"
        )
    comparison_identity = {
        "host": _require_dict(inputs.get("host"), f"{path}.input.host"),
        "jobs": _require_int(inputs.get("jobs"), f"{path}.input.jobs", minimum=1),
        "path": _require_string(inputs.get("path"), f"{path}.input.path"),
        "required_rust_release": inputs.get("required_rust_release"),
        "rustup_tree": rustup_tree,
        "selected_env": _require_dict(
            inputs.get("selected_env"), f"{path}.input.selected_env"
        ),
        "toolchain": _require_dict(inputs.get("toolchain"), f"{path}.input.toolchain"),
    }
    return {
        "path": str(path),
        "sha256": sha256_bytes(raw),
        "lane": lane,
        "compile_units": len(inventory),
        "unit_inventory_sha256": inventory_sha256,
        "message_log": str(message_path),
        "message_log_bytes": message_log_bytes,
        "message_log_sha256": message_log_sha256,
        "revision_identity": revision_identity,
        "comparison_identity": comparison_identity,
    }


def _pending_fields_are_null(entry: dict[str, Any], fields: Sequence[str], label: str) -> None:
    for field in fields:
        if entry.get(field) is not None:
            raise CompileUnitContractError(
                f"{label}.{field} must be null while the baseline is pending"
            )


def load_baseline(path: Path) -> dict[str, Any]:
    """Load the checked-in schema-v3 baseline without inventing measurements."""

    raw = _stable_regular_bytes(path, f"compile-unit baseline {path}")
    try:
        document = json.loads(raw)
    except json.JSONDecodeError as error:
        raise CompileUnitContractError(f"unable to decode baseline {path}: {error}") from error
    baseline = _require_dict(document, str(path))
    if set(baseline) != {
        "artifact_identity",
        "baseline_identity",
        "lanes",
        "policy",
        "required_rust_release",
        "review",
        "schema_version",
    }:
        raise CompileUnitContractError(f"{path} has ambiguous baseline fields")
    if baseline.get("schema_version") != BASELINE_SCHEMA_VERSION:
        raise CompileUnitContractError(
            f"{path} must use schema_version {BASELINE_SCHEMA_VERSION}"
        )
    if baseline.get("artifact_identity") != ARTIFACT_IDENTITY:
        raise CompileUnitContractError(f"{path} has the wrong artifact identity")
    if baseline.get("required_rust_release") != REQUIRED_RUST_RELEASE:
        raise CompileUnitContractError(
            f"{path} must require Rust {REQUIRED_RUST_RELEASE}"
        )
    policy = _require_dict(baseline.get("policy"), f"{path}.policy")
    if policy != {
        "max_compile_unit_growth": 0,
        "required_profile_mode": REQUIRED_PROFILE_MODE,
    }:
        raise CompileUnitContractError(
            f"{path}.policy must require cold profiles with zero unit growth"
        )

    identity = _require_dict(baseline.get("baseline_identity"), f"{path}.baseline_identity")
    identity_status = identity.get("status")
    identity_fields = (
        "git_revision",
        "source_sha256",
        "manifest_tree_sha256",
        "cargo_lock_sha256",
        "cargo_lock_bytes",
        "qualification_sha256",
        "qualification_bytes",
        "qualification_artifact_id",
        "qualification_reviewed_by",
        "cargo_cache_bundle_sha256",
        "cargo_cache_bundle_bytes",
        "cargo_cache_tree_sha256",
        "cargo_cache_tree_bytes",
        "cargo_cache_tree_files",
        "cargo_cache_tree_records",
        "comparison_identity",
    )
    if set(identity) != {*identity_fields, "reason", "status"}:
        raise CompileUnitContractError(
            f"{path}.baseline_identity has ambiguous fields"
        )
    if identity_status == "pending":
        _require_string(identity.get("reason"), f"{path}.baseline_identity.reason")
        _pending_fields_are_null(identity, identity_fields, f"{path}.baseline_identity")
    elif identity_status == "qualified":
        if identity.get("reason") is not None:
            raise CompileUnitContractError(
                f"{path}.baseline_identity.reason must be null when qualified"
            )
        _require_git_sha(identity.get("git_revision"), f"{path}.baseline_identity.git_revision")
        for field in (
            "source_sha256",
            "manifest_tree_sha256",
            "cargo_lock_sha256",
            "qualification_sha256",
            "cargo_cache_bundle_sha256",
            "cargo_cache_tree_sha256",
        ):
            _require_sha256(identity.get(field), f"{path}.baseline_identity.{field}")
        _require_int(
            identity.get("cargo_lock_bytes"),
            f"{path}.baseline_identity.cargo_lock_bytes",
            minimum=1,
        )
        _require_int(
            identity.get("qualification_bytes"),
            f"{path}.baseline_identity.qualification_bytes",
            minimum=1,
        )
        for field in (
            "cargo_cache_bundle_bytes",
            "cargo_cache_tree_bytes",
            "cargo_cache_tree_files",
            "cargo_cache_tree_records",
        ):
            _require_int(
                identity.get(field),
                f"{path}.baseline_identity.{field}",
                minimum=1,
            )
        _require_qualification_artifact_id(
            identity.get("qualification_artifact_id"),
            f"{path}.baseline_identity.qualification_artifact_id",
        )
        _require_review_string(
            identity.get("qualification_reviewed_by"),
            f"{path}.baseline_identity.qualification_reviewed_by",
        )
        comparison = _require_dict(
            identity.get("comparison_identity"),
            f"{path}.baseline_identity.comparison_identity",
        )
        if comparison.get("required_rust_release") != REQUIRED_RUST_RELEASE:
            raise CompileUnitContractError(
                f"{path} qualified comparison identity has the wrong Rust release"
            )
    else:
        raise CompileUnitContractError(
            f"{path}.baseline_identity.status must be pending or qualified"
        )

    lanes = _require_dict(baseline.get("lanes"), f"{path}.lanes")
    if set(lanes) != set(REQUIRED_LANES):
        raise CompileUnitContractError(
            f"{path}.lanes must contain exactly: {', '.join(REQUIRED_LANES)}"
        )
    lane_fields = (
        "compile_units",
        "unit_inventory_sha256",
        "profile_report_sha256",
        "cargo_message_log_sha256",
        "cargo_message_log_bytes",
    )
    for lane, value in lanes.items():
        entry = _require_dict(value, f"{path}.lanes.{lane}")
        if set(entry) != {*lane_fields, "reason", "status"}:
            raise CompileUnitContractError(
                f"{path}.lanes.{lane} has ambiguous fields"
            )
        status = entry.get("status")
        if status == "pending":
            _require_string(entry.get("reason"), f"{path}.lanes.{lane}.reason")
            _pending_fields_are_null(entry, lane_fields, f"{path}.lanes.{lane}")
        elif status == "qualified":
            if entry.get("reason") is not None:
                raise CompileUnitContractError(
                    f"{path}.lanes.{lane}.reason must be null when qualified"
                )
            _require_int(
                entry.get("compile_units"),
                f"{path}.lanes.{lane}.compile_units",
                minimum=1,
            )
            for field in (
                "unit_inventory_sha256",
                "profile_report_sha256",
                "cargo_message_log_sha256",
            ):
                _require_sha256(entry.get(field), f"{path}.lanes.{lane}.{field}")
            _require_int(
                entry.get("cargo_message_log_bytes"),
                f"{path}.lanes.{lane}.cargo_message_log_bytes",
            )
        else:
            raise CompileUnitContractError(
                f"{path}.lanes.{lane}.status must be pending or qualified"
            )
        if status != identity_status:
            raise CompileUnitContractError(
                f"{path}.lanes.{lane}.status must match baseline_identity.status"
            )
    review = _require_dict(baseline.get("review"), f"{path}.review")
    if set(review) != {
        "artifact_id",
        "lane_records_sha256",
        "profile_bundle_bytes",
        "profile_bundle_sha256",
        "reviewed_by",
    }:
        raise CompileUnitContractError(f"{path}.review has ambiguous fields")
    if identity_status == "pending":
        _pending_fields_are_null(
            review,
            (
                "artifact_id",
                "lane_records_sha256",
                "profile_bundle_bytes",
                "profile_bundle_sha256",
                "reviewed_by",
            ),
            f"{path}.review",
        )
    else:
        _require_qualification_artifact_id(
            review.get("artifact_id"), f"{path}.review.artifact_id"
        )
        _require_review_string(review.get("reviewed_by"), f"{path}.review.reviewed_by")
        bundle_rows = [
            {"lane": lane, **lanes[lane]}
            for lane in REQUIRED_LANES
        ]
        expected_lane_records = sha256_bytes(canonical_json_bytes(bundle_rows))
        _require_int(
            review.get("profile_bundle_bytes"),
            f"{path}.review.profile_bundle_bytes",
            minimum=1,
        )
        _require_sha256(
            review.get("profile_bundle_sha256"),
            f"{path}.review.profile_bundle_sha256",
        )
        if (
            _require_sha256(
                review.get("lane_records_sha256"),
                f"{path}.review.lane_records_sha256",
            )
            != expected_lane_records
        ):
            raise CompileUnitContractError(
                f"{path}.review.lane_records_sha256 does not bind the four lane records"
            )
    baseline["_document_sha256"] = sha256_bytes(raw)
    return baseline


def evaluate(baseline_path: Path, profile_paths: Sequence[Path]) -> dict[str, Any]:
    """Evaluate four actual-lane reports against an exact no-growth baseline."""

    baseline = load_baseline(baseline_path)
    profiles: dict[str, dict[str, Any]] = {}
    for path in profile_paths:
        profile = load_profile(path)
        lane = profile["lane"]
        if lane in profiles:
            raise CompileUnitContractError(f"duplicate profile report for lane {lane}")
        profiles[lane] = profile

    findings: list[dict[str, Any]] = []
    baseline_identity = baseline["baseline_identity"]
    baseline_qualified = baseline_identity["status"] == "qualified"
    if not baseline_qualified:
        findings.append(
            {
                "code": "baseline.unqualified",
                "reason": baseline_identity["reason"],
            }
        )

    if profiles:
        revision_identities = {
            canonical_json_bytes(profile["revision_identity"]) for profile in profiles.values()
        }
        comparison_identities = {
            canonical_json_bytes(profile["comparison_identity"])
            for profile in profiles.values()
        }
        if len(revision_identities) != 1:
            raise CompileUnitContractError(
                "candidate lane reports do not share one source revision, manifest tree, and lock"
            )
        if len(comparison_identities) != 1:
            raise CompileUnitContractError(
                "candidate lane reports do not share one host/toolchain/jobs/environment identity"
            )

    lanes: list[dict[str, Any]] = []
    for lane in REQUIRED_LANES:
        baseline_lane = baseline["lanes"][lane]
        profile = profiles.get(lane)
        if baseline_lane["status"] != "qualified":
            findings.append(
                {
                    "code": "baseline.lane_unqualified",
                    "lane": lane,
                    "reason": baseline_lane["reason"],
                }
            )
        if profile is None:
            findings.append({"code": "profile.missing", "lane": lane})
            lanes.append(
                {
                    "lane": lane,
                    "baseline_compile_units": baseline_lane["compile_units"],
                    "candidate_compile_units": None,
                    "within_budget": False,
                }
            )
            continue

        within_budget = False
        if baseline_lane["status"] == "qualified":
            baseline_units = baseline_lane["compile_units"]
            candidate_units = profile["compile_units"]
            within_budget = candidate_units <= baseline_units
            if not within_budget:
                findings.append(
                    {
                        "code": "compile_units.growth",
                        "lane": lane,
                        "baseline": baseline_units,
                        "candidate": candidate_units,
                        "allowed_growth": 0,
                    }
                )
        lanes.append(
            {
                "lane": lane,
                "baseline_compile_units": baseline_lane["compile_units"],
                "candidate_compile_units": profile["compile_units"],
                "candidate_profile": {
                    "path": profile["path"],
                    "sha256": profile["sha256"],
                },
                "cargo_message_log": {
                    "path": profile["message_log"],
                    "bytes": profile["message_log_bytes"],
                    "sha256": profile["message_log_sha256"],
                },
                "unit_inventory_sha256": profile["unit_inventory_sha256"],
                "within_budget": within_budget,
            }
        )

    if baseline_qualified and profiles:
        candidate_identity = next(iter(profiles.values()))["comparison_identity"]
        if candidate_identity != baseline_identity["comparison_identity"]:
            findings.append({"code": "profile.comparison_identity_mismatch"})

    findings.sort(key=canonical_json_bytes)
    return {
        "schema_version": REPORT_SCHEMA_VERSION,
        "valid": not findings,
        "artifact_identity": ARTIFACT_IDENTITY,
        "required_rust_release": REQUIRED_RUST_RELEASE,
        "max_compile_unit_growth": 0,
        "baseline": {
            "path": str(baseline_path),
            "sha256": baseline["_document_sha256"],
            "status": baseline_identity["status"],
        },
        "candidate_revision_identity": (
            next(iter(profiles.values()))["revision_identity"] if profiles else None
        ),
        "lanes": lanes,
        "findings": findings,
    }


def write_json_report(report: dict[str, Any], target: Path) -> None:
    """Write deterministic evaluation JSON."""

    rendered = json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    if target == Path("-"):
        sys.stdout.write(rendered)
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(rendered, encoding="utf-8")


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        report = evaluate(args.baseline, args.profile_report)
        write_json_report(report, args.json_out)
    except (OSError, CompileUnitContractError, ValueError) as error:
        print(f"check_compile_unit_budget: {error}", file=sys.stderr)
        return 2
    return 0 if report["valid"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
