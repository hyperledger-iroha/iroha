#!/usr/bin/env python3
"""Closed data contracts for execution-disabled formal and fuzz handoffs.

This module deliberately contains no artifact transport, process launch, Cargo,
tool resolution, or network surface. It validates an exact checked pending
template and a separately transported qualified schema-v1 overlay, then builds
the blocked data receipt which a future isolated executor may consume only
after a separately reviewed schema change.
"""

from __future__ import annotations

import copy
import hashlib
import json
from pathlib import PurePosixPath
import re
import stat
from typing import Any, Dict, Mapping, Sequence
import unicodedata


HANDOFF_SCHEMA_VERSION = 1
QUALIFICATION_SCHEMA_VERSION = 1
MAX_HANDOFF_BYTES = 128 * 1024
MAX_QUALIFICATION_BYTES = {
    "sumeragi-formal": 64 * 1024,
    "nightly-fuzz": 128 * 1024,
}
MAX_RECORD_BYTES = MAX_HANDOFF_BYTES
MAX_CONTRACT_SOURCE_BYTES = 4 * 1024 * 1024
MAX_LOCK_BYTES = 16 * 1024 * 1024
MAX_MEMBER_BYTES = 4 * 1024 * 1024 * 1024
MAX_TREE_BYTES = 64 * 1024 * 1024 * 1024
MAX_SOURCE_RECORDS = 250_000
MAX_TREE_RECORDS = 500_000
MAX_CACHE_RECORDS = 250_000
MAX_PAYLOAD_RECORDS = 150_000
MAX_FORMAL_BUNDLE_BYTES = 16 * 1024 * 1024 * 1024
MAX_FUZZ_BUNDLE_BYTES = 8 * 1024 * 1024 * 1024
MAX_BUNDLE_BYTES = MAX_FORMAL_BUNDLE_BYTES
MAX_ARTIFACT_ID = (1 << 63) - 1
REPOSITORY = "hyperledger/iroha"
CORRIDORS = ("sumeragi-formal", "nightly-fuzz")
PENDING_PATHS = {
    "sumeragi-formal": "ci/sumeragi_formal_qualification.json",
    "nightly-fuzz": "ci/authenticated_fuzz_inputs.json",
}
# TODO: Replace this data-only blocker only after a separately reviewed kernel
# isolation attestation and executor require a new closed handoff schema.
KERNEL_BLOCKER = "kernel_write_isolation_unavailable"
ACTIVITY_FLAGS = (
    "artifact_lookup_started",
    "cargo_fuzz_started",
    "cargo_started",
    "formal_started",
    "java_started",
    "network_started",
    "rustc_started",
    "rustup_started",
    "source_snapshot_created",
    "target_created",
    "tools_resolved",
    "transcript_created",
    "workload_started",
)
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
ARTIFACT_ID = re.compile(r"[1-9][0-9]{0,18}\Z")
REVIEW_VALUE = re.compile(r"[!-~]{1,256}\Z")

FORMAL_SOURCE_PATHS = (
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
NORITO_FUZZ_TARGETS = (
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
IVM_FUZZ_TARGETS = ("tlv_validate", "kotodama_lower", "numeric_v1")
FUZZ_SOURCE_PATHS = (
    "scripts/fuzz_smoke.sh",
    "crates/norito/fuzz/Cargo.toml",
    "crates/ivm/fuzz/Cargo.toml",
    *("crates/norito/fuzz/fuzz_targets/" + name + ".rs" for name in NORITO_FUZZ_TARGETS),
    *("crates/ivm/fuzz/fuzz_targets/" + name + ".rs" for name in IVM_FUZZ_TARGETS),
)
SOURCE_PATHS = {
    "sumeragi-formal": FORMAL_SOURCE_PATHS,
    "nightly-fuzz": FUZZ_SOURCE_PATHS,
}

FORMAL_TOOL_REQUIREMENTS: Dict[str, Any] = {
    "apalache": {
        "archive_sha256": (
            "e0ebea7e45c8f99df8d92f2755101dda84ab71df06d1ec3a21955d3b53a886e2"
        ),
        "jar_sha256": (
            "1ac65e9c16595c19241519b209c8055d1aa79bf718f23df7cde5cf9b3dd88f2a"
        ),
        "launcher_sha256": (
            "bda52d2dbdbc7f6e95289a69dfe7ddeb162493ddd3501898d33ea7d1da3a8cd7"
        ),
        "version": "0.52.2",
    },
    "java": {"distribution": "temurin", "major": 17},
    "rust": {"release": "1.93.1"},
    "tla2tools": {
        "jar_sha256": (
            "936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88"
        ),
        "version": "1.7.4",
    },
    "tlapm": {
        "archive_sha256": (
            "a686da5dc31892edcd02f25bb14061427e29e16317002d43c5b5be970d1d5daf"
        ),
        "commit": "3ab43c7ff31db4ced850619d4746fa4c841a7681",
        "linux_asset_id": "482292328",
        "version": "1.6.0-pre",
    },
    "verus": {
        "archive_sha256": (
            "d234121e38718860e00edaadd2807278f720f9715f8d6c90e22f5d606be92cf1"
        ),
        "platform": "x86-linux",
        "version": "0.2026.05.31.5dd6d83",
    },
}

FUZZ_EXECUTION_CONTRACT: Dict[str, Any] = {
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
    "targets": {
        "ivm": list(IVM_FUZZ_TARGETS),
        "norito": list(NORITO_FUZZ_TARGETS),
    },
    "transcript": {
        "bounded": True,
        "per_target": True,
        "stable_identity_required": True,
    },
}

FORMAL_PENDING: Dict[str, Any] = {
    "formal_workspace": {
        "cargo_manifest": {
            "bytes": 581,
            "sha256": "040e35912408afa7b42172a2caa030579adf124b32b0291905b8aaef6db5be98",
        },
        "harness_lock": {
            "bytes": 3655,
            "sha256": "9c49a60551d9f66c8786f2497cb107fb3214fb3420c4f5c23ba3d24814b3f97e",
        },
    },
    "formal_tools": {
        "payload_tree": {"bytes": None, "files": None, "sha256": None},
        "requirements": FORMAL_TOOL_REQUIREMENTS,
    },
    "input_bundle": {"artifact_id": None, "bytes": None, "sha256": None},
    "qualification": "pending",
    "reason": (
        "Pending an independently reviewed immutable formal-input bundle and "
        "authenticated executor; no formal tool or Cargo workload may start."
    ),
    "required_source_commit": None,
    "reviewed_by": None,
    "schema_version": QUALIFICATION_SCHEMA_VERSION,
    "workspace_source_manifest_sha256": None,
}


def _empty_file(relative_path: str) -> Dict[str, Any]:
    return {"bytes": None, "relative_path": relative_path, "sha256": None}


def _empty_tree() -> Dict[str, Any]:
    return {"bytes": None, "files": None, "records": None, "sha256": None}


FUZZ_PENDING: Dict[str, Any] = {
    "artifact_repository": REPOSITORY,
    "cargo_cache": {"normalized_tree": _empty_tree()},
    "cargo_fuzz": {**_empty_file("tools/cargo-fuzz"), "version": "0.13.2"},
    "execution_contract": FUZZ_EXECUTION_CONTRACT,
    "fuzz_workspaces": {
        "ivm": {
            "lock": _empty_file("locks/ivm/Cargo.lock"),
            "manifest": {
                "bytes": 699,
                "path": "crates/ivm/fuzz/Cargo.toml",
                "sha256": (
                    "071a3bb9eb6ca307b1ec84963a3eadc80dd5aba9791944024753e938b5953e34"
                ),
            },
        },
        "norito": {
            "lock": _empty_file("locks/norito/Cargo.lock"),
            "manifest": {
                "bytes": 1436,
                "path": "crates/norito/fuzz/Cargo.toml",
                "sha256": "b0f3f178c0112ec78073cc439576ba14873b349b7328ba7ea66be564458814a7",
            },
        },
    },
    "host_triple": "x86_64-unknown-linux-gnu",
    "input_bundle": {
        "artifact_id": None,
        "bytes": None,
        "format": "deterministic-zip-v1",
        "sha256": None,
    },
    "nightly_toolchain": {
        "cargo": _empty_file(
            "rustup-home/toolchains/nightly-2025-05-08-"
            "x86_64-unknown-linux-gnu/bin/cargo"
        ),
        "name": "nightly-2025-05-08",
        "rustc": _empty_file(
            "rustup-home/toolchains/nightly-2025-05-08-"
            "x86_64-unknown-linux-gnu/bin/rustc"
        ),
        "rustdoc": _empty_file(
            "rustup-home/toolchains/nightly-2025-05-08-"
            "x86_64-unknown-linux-gnu/bin/rustdoc"
        ),
        "tree": _empty_tree(),
    },
    "qualification": "pending",
    "reason": (
        "Pending an independently reviewed immutable nightly fuzz bundle, "
        "downloaded-artifact qualification, and authenticated offline executor; "
        "no artifact lookup, Rust tool, or fuzz workload may start."
    ),
    "required_source_commit": None,
    "reviewed_by": None,
    "rustup": _empty_file("tools/rustup"),
    "schema_version": QUALIFICATION_SCHEMA_VERSION,
    "workspace_source_manifest_sha256": None,
}

PENDING_TEMPLATES = {
    "sumeragi-formal": FORMAL_PENDING,
    "nightly-fuzz": FUZZ_PENDING,
}
SELECTED_INPUT_KEYS = {
    "sumeragi-formal": ("formal_tools", "formal_workspace", "input_bundle"),
    "nightly-fuzz": (
        "artifact_repository",
        "cargo_cache",
        "cargo_fuzz",
        "execution_contract",
        "fuzz_workspaces",
        "host_triple",
        "input_bundle",
        "nightly_toolchain",
        "rustup",
    ),
}


def _corridor(value: Any) -> str:
    if not isinstance(value, str) or value not in CORRIDORS:
        raise ValueError("unknown formal/fuzz corridor")
    return value


def _json_equal(left: Any, right: Any) -> bool:
    """Compare JSON values without Python's bool/int or int/float equality."""

    try:
        return json.dumps(
            left, sort_keys=True, separators=(",", ":"), allow_nan=False
        ) == json.dumps(
            right, sort_keys=True, separators=(",", ":"), allow_nan=False
        )
    except (RecursionError, TypeError, ValueError) as error:
        raise ValueError("JSON contract is not canonicalizable") from error


def strict_json(payload: bytes, *, label: str) -> Dict[str, Any]:
    """Decode one bounded UTF-8 JSON object with duplicate/NaN rejection."""

    if not 0 < len(payload) <= MAX_HANDOFF_BYTES:
        raise ValueError(label + " must be a non-empty bounded JSON record")

    def pairs(rows: Sequence[tuple[str, Any]]) -> Dict[str, Any]:
        result: Dict[str, Any] = {}
        for key, value in rows:
            if key in result:
                raise ValueError("duplicate JSON field: " + key)
            result[key] = value
        return result

    def constant(value: str) -> None:
        raise ValueError("non-finite JSON value: " + value)

    try:
        value = json.loads(
            payload.decode("utf-8", errors="strict"),
            object_pairs_hook=pairs,
            parse_constant=constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError, RecursionError) as error:
        raise ValueError(label + " is not strict JSON: " + str(error)) from error
    if not isinstance(value, dict):
        raise ValueError(label + " must be a JSON object")
    return value


def canonical_json_bytes(document: Mapping[str, Any]) -> bytes:
    """Return the compact canonical handoff representation."""

    try:
        payload = (
            json.dumps(
                document,
                sort_keys=True,
                separators=(",", ":"),
                allow_nan=False,
            )
            + "\n"
        ).encode("utf-8")
    except (RecursionError, TypeError, ValueError) as error:
        raise ValueError("formal/fuzz handoff is not canonicalizable") from error
    if not 0 < len(payload) <= MAX_RECORD_BYTES:
        raise ValueError("formal/fuzz handoff exceeds its byte limit")
    return payload


def _positive_int(value: Any, *, label: str, maximum: int) -> int:
    if type(value) is not int or not 0 < value <= maximum:
        raise ValueError(label + " must be a bounded positive integer")
    return value


def validate_artifact_id(value: Any, *, label: str) -> str:
    """Return one canonical positive signed-64-bit artifact identifier."""

    if (
        not isinstance(value, str)
        or ARTIFACT_ID.fullmatch(value) is None
        or int(value) > MAX_ARTIFACT_ID
    ):
        raise ValueError(label + " must be a canonical positive artifact ID")
    return value


def _validate_sha256(value: Any, *, label: str) -> str:
    if not isinstance(value, str) or SHA256.fullmatch(value) is None:
        raise ValueError(label + " must be a lowercase SHA-256")
    return value


def _validate_commit(value: Any, *, label: str) -> str:
    if not isinstance(value, str) or COMMIT.fullmatch(value) is None:
        raise ValueError(label + " must be a lowercase 40-character commit")
    return value


def _validate_reviewer(value: Any, *, label: str) -> str:
    if not isinstance(value, str) or REVIEW_VALUE.fullmatch(value) is None:
        raise ValueError(label + " must be printable non-space ASCII")
    return value


def _validate_absolute_path(value: Any, *, label: str) -> str:
    if (
        not isinstance(value, str)
        or value == "/"
        or "\x00" in value
        or value.startswith("//")
    ):
        raise ValueError(label + " path is invalid")
    pure = PurePosixPath(value)
    if (
        not pure.is_absolute()
        or pure.as_posix() != value
        or any(part in {"", ".", ".."} for part in pure.parts[1:])
    ):
        raise ValueError(label + " path is invalid")
    return value


def _path_within(path: str, root: str) -> bool:
    pure_path = PurePosixPath(unicodedata.normalize("NFC", path).casefold())
    pure_root = PurePosixPath(unicodedata.normalize("NFC", root).casefold())
    return pure_path == pure_root or pure_root in pure_path.parents


def _validate_relative_path(value: Any, *, label: str) -> str:
    if not isinstance(value, str) or "\\" in value:
        raise ValueError(label + " path is unsafe")
    pure = PurePosixPath(value)
    if (
        not value
        or pure.is_absolute()
        or pure.as_posix() != value
        or any(part in {"", ".", ".."} for part in pure.parts)
        or len(value.encode("utf-8")) > 4096
        or len(pure.parts) > 128
    ):
        raise ValueError(label + " path is unsafe")
    return value


def _validate_tree(
    value: Any,
    *,
    label: str,
    maximum_records: int,
    minimum_directory_records: int,
) -> Dict[str, int]:
    if not isinstance(value, dict) or set(value) != {
        "bytes",
        "files",
        "records",
        "sha256",
    }:
        raise ValueError(label + " tree identity is ambiguous")
    bytes_value = _positive_int(
        value["bytes"], label=label + ".bytes", maximum=MAX_TREE_BYTES
    )
    files = _positive_int(
        value["files"], label=label + ".files", maximum=maximum_records
    )
    records = _positive_int(
        value["records"], label=label + ".records", maximum=maximum_records
    )
    if records < files + minimum_directory_records:
        raise ValueError(label + " tree counts are inconsistent")
    _validate_sha256(value["sha256"], label=label + ".sha256")
    return {"bytes": bytes_value, "files": files, "records": records}


def _validate_source_files(value: Any, *, corridor: str, label: str) -> None:
    expected = SOURCE_PATHS[_corridor(corridor)]
    if not isinstance(value, dict) or set(value) != set(expected):
        raise ValueError(label + " source inventory differs from the corridor")
    windows_keys = set()
    for relative in sorted(value):
        _validate_relative_path(relative, label=label + " source")
        windows_key = relative.casefold().rstrip(" .")
        if windows_key in windows_keys:
            raise ValueError(label + " source paths collide")
        windows_keys.add(windows_key)
        identity = value[relative]
        if not isinstance(identity, dict) or set(identity) != {"bytes", "sha256"}:
            raise ValueError(label + " source identity is ambiguous")
        _positive_int(
            identity["bytes"],
            label=label + " source bytes",
            maximum=MAX_CONTRACT_SOURCE_BYTES,
        )
        _validate_sha256(identity["sha256"], label=label + " source SHA-256")


def validate_pending_template(
    document: Dict[str, Any], corridor: str
) -> Dict[str, Any]:
    """Validate one checked record as the exact corridor pending template."""

    name = _corridor(corridor)
    if not isinstance(document, dict) or not _json_equal(
        document, PENDING_TEMPLATES[name]
    ):
        raise ValueError("pending " + name + " template differs from its exact contract")
    return document


def _qualified_header(document: Dict[str, Any], corridor: str) -> None:
    expected = PENDING_TEMPLATES[corridor]
    if not isinstance(document, dict) or set(document) != set(expected):
        raise ValueError("external " + corridor + " qualification is ambiguous")
    if (
        document["qualification"] != "qualified"
        or document["reason"] is not None
        or type(document["schema_version"]) is not int
        or document["schema_version"] != QUALIFICATION_SCHEMA_VERSION
    ):
        raise ValueError("external " + corridor + " qualification header is invalid")
    _validate_commit(
        document["required_source_commit"],
        label="external " + corridor + " source commit",
    )
    _validate_reviewer(
        document["reviewed_by"], label="external " + corridor + " reviewer"
    )
    _validate_sha256(
        document["workspace_source_manifest_sha256"],
        label="external " + corridor + " source manifest",
    )


def _validate_formal_qualified(document: Dict[str, Any]) -> None:
    expected = copy.deepcopy(FORMAL_PENDING)
    payload = document.get("formal_tools")
    if not isinstance(payload, dict) or set(payload) != {"payload_tree", "requirements"}:
        raise ValueError("external formal tool identity is ambiguous")
    tree = payload["payload_tree"]
    if not isinstance(tree, dict) or set(tree) != {"bytes", "files", "sha256"}:
        raise ValueError("external formal payload tree is ambiguous")
    payload_bytes = _positive_int(
        tree["bytes"], label="external formal payload bytes", maximum=MAX_TREE_BYTES
    )
    _positive_int(
        tree["files"],
        label="external formal payload files",
        maximum=MAX_PAYLOAD_RECORDS,
    )
    _validate_sha256(tree["sha256"], label="external formal payload SHA-256")

    bundle = document.get("input_bundle")
    if not isinstance(bundle, dict) or set(bundle) != {"artifact_id", "bytes", "sha256"}:
        raise ValueError("external formal bundle identity is ambiguous")
    if (
        type(bundle["artifact_id"]) is not int
        or not 0 < bundle["artifact_id"] <= MAX_ARTIFACT_ID
    ):
        raise ValueError("external formal bundle artifact is not signed-64")
    bundle_bytes = _positive_int(
        bundle["bytes"],
        label="external formal bundle bytes",
        maximum=MAX_FORMAL_BUNDLE_BYTES,
    )
    if bundle_bytes < payload_bytes:
        raise ValueError("external formal bundle byte count is inconsistent")
    _validate_sha256(bundle["sha256"], label="external formal bundle SHA-256")

    expected["formal_tools"]["payload_tree"] = copy.deepcopy(tree)
    expected["input_bundle"] = copy.deepcopy(bundle)
    for field in (
        "qualification",
        "reason",
        "required_source_commit",
        "reviewed_by",
        "workspace_source_manifest_sha256",
    ):
        expected[field] = document[field]
    if not _json_equal(document, expected):
        raise ValueError("external formal qualification differs from its reserved schema")


def _validate_file_identity(
    value: Any, expected: Mapping[str, Any], *, label: str
) -> int:
    if not isinstance(value, dict) or set(value) != set(expected):
        raise ValueError(label + " identity is ambiguous")
    if value["relative_path"] != expected["relative_path"]:
        raise ValueError(label + " relative path differs")
    if "version" in expected and value["version"] != expected["version"]:
        raise ValueError(label + " version differs")
    size = _positive_int(
        value["bytes"], label=label + " bytes", maximum=MAX_MEMBER_BYTES
    )
    _validate_sha256(value["sha256"], label=label + " SHA-256")
    return size


def _validate_fuzz_qualified(document: Dict[str, Any]) -> None:
    expected = copy.deepcopy(FUZZ_PENDING)
    cache = document.get("cargo_cache")
    if not isinstance(cache, dict) or set(cache) != {"normalized_tree"}:
        raise ValueError("external fuzz Cargo cache identity is ambiguous")
    cache_shape = _validate_tree(
        cache["normalized_tree"],
        label="external fuzz Cargo cache",
        maximum_records=MAX_CACHE_RECORDS,
        minimum_directory_records=2,
    )
    expected["cargo_cache"] = copy.deepcopy(cache)

    variable_bytes = 0
    for name in ("cargo_fuzz", "rustup"):
        observed = document.get(name)
        variable_bytes += _validate_file_identity(
            observed, expected[name], label="external fuzz " + name
        )
        expected[name] = copy.deepcopy(observed)

    toolchain = document.get("nightly_toolchain")
    if not isinstance(toolchain, dict) or set(toolchain) != {
        "cargo",
        "name",
        "rustc",
        "rustdoc",
        "tree",
    }:
        raise ValueError("external fuzz nightly toolchain is ambiguous")
    tree_shape = _validate_tree(
        toolchain["tree"],
        label="external fuzz nightly toolchain",
        maximum_records=MAX_TREE_RECORDS,
        minimum_directory_records=1,
    )
    embedded_bytes = 0
    for name in ("cargo", "rustc", "rustdoc"):
        embedded_bytes += _validate_file_identity(
            toolchain[name],
            expected["nightly_toolchain"][name],
            label="external fuzz nightly " + name,
        )
    if (
        toolchain["name"] != expected["nightly_toolchain"]["name"]
        or tree_shape["files"] < 3
        or tree_shape["bytes"] < embedded_bytes
    ):
        raise ValueError("external fuzz nightly toolchain differs")
    expected["nightly_toolchain"] = copy.deepcopy(toolchain)

    workspaces = document.get("fuzz_workspaces")
    if not isinstance(workspaces, dict) or set(workspaces) != {"ivm", "norito"}:
        raise ValueError("external fuzz workspace identity is ambiguous")
    lock_bytes = 0
    for family in ("ivm", "norito"):
        workspace = workspaces[family]
        fixed = expected["fuzz_workspaces"][family]
        if not isinstance(workspace, dict) or set(workspace) != {"lock", "manifest"}:
            raise ValueError("external fuzz " + family + " workspace is ambiguous")
        lock = workspace["lock"]
        if not isinstance(lock, dict) or set(lock) != set(fixed["lock"]):
            raise ValueError("external fuzz " + family + " lock is ambiguous")
        if lock["relative_path"] != fixed["lock"]["relative_path"]:
            raise ValueError("external fuzz " + family + " lock path differs")
        lock_bytes += _positive_int(
            lock["bytes"],
            label="external fuzz " + family + " lock bytes",
            maximum=MAX_LOCK_BYTES,
        )
        _validate_sha256(lock["sha256"], label="external fuzz " + family + " lock")
        if not _json_equal(workspace["manifest"], fixed["manifest"]):
            raise ValueError("external fuzz " + family + " manifest differs")
    expected["fuzz_workspaces"] = copy.deepcopy(workspaces)

    bundle = document.get("input_bundle")
    if not isinstance(bundle, dict) or set(bundle) != {
        "artifact_id",
        "bytes",
        "format",
        "sha256",
    }:
        raise ValueError("external fuzz bundle identity is ambiguous")
    validate_artifact_id(bundle["artifact_id"], label="external fuzz bundle artifact")
    bundle_bytes = _positive_int(
        bundle["bytes"],
        label="external fuzz bundle bytes",
        maximum=MAX_FUZZ_BUNDLE_BYTES,
    )
    if bundle["format"] != expected["input_bundle"]["format"]:
        raise ValueError("external fuzz bundle format differs")
    _validate_sha256(bundle["sha256"], label="external fuzz bundle SHA-256")
    minimum = cache_shape["bytes"] + tree_shape["bytes"] + variable_bytes + lock_bytes
    if bundle_bytes < minimum:
        raise ValueError("external fuzz bundle byte count is inconsistent")
    expected["input_bundle"] = copy.deepcopy(bundle)

    for field in (
        "qualification",
        "reason",
        "required_source_commit",
        "reviewed_by",
        "workspace_source_manifest_sha256",
    ):
        expected[field] = document[field]
    if not _json_equal(document, expected):
        raise ValueError("external fuzz qualification differs from its reserved schema")


def validate_qualified_overlay(
    document: Dict[str, Any], pending: Dict[str, Any], corridor: str
) -> Dict[str, Any]:
    """Validate external Q as the exact non-executable schema-v1 overlay."""

    name = _corridor(corridor)
    validate_pending_template(pending, name)
    _qualified_header(document, name)
    if name == "sumeragi-formal":
        _validate_formal_qualified(document)
    else:
        _validate_fuzz_qualified(document)
    return document


def selected_input(
    qualified: Dict[str, Any], corridor: str
) -> Dict[str, Any]:
    """Copy only the selected corridor's exact domain input payload."""

    name = _corridor(corridor)
    return {
        key: copy.deepcopy(qualified[key]) for key in SELECTED_INPUT_KEYS[name]
    }


def source_manifest(document: Mapping[str, Any], *, label: str) -> Dict[str, Any]:
    """Validate and copy a complete exact-source fingerprint document."""

    if not isinstance(document, dict) or set(document) != {
        "bytes",
        "deleted",
        "files",
        "sha256",
    }:
        raise ValueError(label + " source manifest is ambiguous")
    bytes_value = _positive_int(
        document["bytes"], label=label + " source bytes", maximum=MAX_TREE_BYTES
    )
    files = _positive_int(
        document["files"],
        label=label + " source files",
        maximum=MAX_SOURCE_RECORDS,
    )
    if type(document["deleted"]) is not int or document["deleted"] != 0:
        raise ValueError(label + " exact source manifest must have zero deleted paths")
    digest = _validate_sha256(document["sha256"], label=label + " source SHA-256")
    return {"bytes": bytes_value, "deleted": 0, "files": files, "sha256": digest}


def build_handoff(
    *,
    corridor: str,
    control: Dict[str, Any],
    source: Dict[str, Any],
    pending_identity: Dict[str, Any],
    qualification_identity: Dict[str, Any],
    qualified: Dict[str, Any],
    selected_source_files: Dict[str, Any],
) -> Dict[str, Any]:
    """Build one closed, explicitly non-executable corridor handoff."""

    name = _corridor(corridor)
    validate_qualified_overlay(qualified, PENDING_TEMPLATES[name], name)
    _validate_source_files(
        selected_source_files, corridor=name, label="prepared " + name
    )
    document = {
        "blockers": [KERNEL_BLOCKER],
        **{field: False for field in ACTIVITY_FLAGS},
        "control": copy.deepcopy(control),
        "corridor": name,
        "external_qualification": {
            **copy.deepcopy(qualification_identity),
            "qualification": "qualified",
            "reason": qualified["reason"],
            "required_source_commit": qualified["required_source_commit"],
            "reviewed_by": qualified["reviewed_by"],
            "schema_version": qualified["schema_version"],
            "workspace_source_manifest_sha256": qualified[
                "workspace_source_manifest_sha256"
            ],
        },
        "handoff": "prepared",
        "pending_template": copy.deepcopy(pending_identity),
        "repository": REPOSITORY,
        "schema_version": HANDOFF_SCHEMA_VERSION,
        "selected_input": selected_input(qualified, name),
        "selected_source_files": copy.deepcopy(selected_source_files),
        "source": copy.deepcopy(source),
        "status": "blocked",
    }
    validate_handoff(document)
    return document


def _file_identity(value: Any, *, label: str) -> None:
    if not isinstance(value, dict) or set(value) != {
        "st_ctime_ns",
        "st_dev",
        "st_ino",
        "st_mode",
        "st_mtime_ns",
        "st_nlink",
        "st_size",
        "st_uid",
    }:
        raise ValueError(label + " file identity is ambiguous")
    if any(type(item) is not int or item < 0 for item in value.values()):
        raise ValueError(label + " file identity is invalid")


def _root_identity(value: Any, *, label: str) -> None:
    if not isinstance(value, dict) or set(value) != {
        "commit",
        "root",
        "root_identity",
        "workspace_source_manifest",
    }:
        raise ValueError(label + " root identity is ambiguous")
    _validate_commit(value["commit"], label=label + " commit")
    _validate_absolute_path(value["root"], label=label + " root")
    _file_identity(value["root_identity"], label=label + " root")
    if (
        not stat.S_ISDIR(value["root_identity"]["st_mode"])
        or value["root_identity"]["st_nlink"] <= 0
    ):
        raise ValueError(label + " root identity is not a live directory")
    source_manifest(value["workspace_source_manifest"], label=label)


def validate_handoff(document: Dict[str, Any]) -> None:
    """Validate the exact schema and fail-closed state of one handoff."""

    expected_fields = {
        "blockers",
        "control",
        "corridor",
        "external_qualification",
        "handoff",
        "pending_template",
        "repository",
        "schema_version",
        "selected_input",
        "selected_source_files",
        "source",
        "status",
        *ACTIVITY_FLAGS,
    }
    if not isinstance(document, dict) or set(document) != expected_fields:
        raise ValueError("prepared formal/fuzz handoff has ambiguous fields")
    corridor = _corridor(document["corridor"])
    if (
        type(document["schema_version"]) is not int
        or document["schema_version"] != HANDOFF_SCHEMA_VERSION
        or document["handoff"] != "prepared"
        or document["status"] != "blocked"
        or document["blockers"] != [KERNEL_BLOCKER]
        or document["repository"] != REPOSITORY
    ):
        raise ValueError("prepared formal/fuzz handoff header is invalid")
    for field in ACTIVITY_FLAGS:
        if document[field] is not False:
            raise ValueError("prepared formal/fuzz handoff may not enable child activity")

    _root_identity(document["control"], label="prepared control")
    _root_identity(document["source"], label="prepared source")
    control_root = document["control"]["root"]
    source_root = document["source"]["root"]
    control_identity = document["control"]["root_identity"]
    source_identity = document["source"]["root_identity"]
    if (
        _path_within(control_root, source_root)
        or _path_within(source_root, control_root)
        or (control_identity["st_dev"], control_identity["st_ino"])
        == (source_identity["st_dev"], source_identity["st_ino"])
    ):
        raise ValueError("prepared control and source roots must be disjoint")

    pending = document["pending_template"]
    if not isinstance(pending, dict) or set(pending) != {
        "bytes",
        "file_identity",
        "relative_path",
        "sha256",
    }:
        raise ValueError("prepared pending template identity is ambiguous")
    _positive_int(
        pending["bytes"],
        label="prepared pending template bytes",
        maximum=MAX_QUALIFICATION_BYTES[corridor],
    )
    _file_identity(pending["file_identity"], label="prepared pending template")
    if (
        not stat.S_ISREG(pending["file_identity"]["st_mode"])
        or pending["file_identity"]["st_nlink"] != 1
        or pending["file_identity"]["st_size"] != pending["bytes"]
        or pending["relative_path"] != PENDING_PATHS[corridor]
    ):
        raise ValueError("prepared pending template file identity differs")
    _validate_sha256(pending["sha256"], label="prepared pending template SHA-256")

    qualification = document["external_qualification"]
    if not isinstance(qualification, dict) or set(qualification) != {
        "artifact_id",
        "bytes",
        "file_identity",
        "path",
        "qualification",
        "reason",
        "required_source_commit",
        "reviewed_by",
        "schema_version",
        "sha256",
        "workspace_source_manifest_sha256",
    }:
        raise ValueError("prepared external qualification identity is ambiguous")
    q_artifact = validate_artifact_id(
        qualification["artifact_id"], label="prepared qualification artifact"
    )
    _positive_int(
        qualification["bytes"],
        label="prepared qualification bytes",
        maximum=MAX_QUALIFICATION_BYTES[corridor],
    )
    _file_identity(
        qualification["file_identity"], label="prepared external qualification"
    )
    if (
        not stat.S_ISREG(qualification["file_identity"]["st_mode"])
        or qualification["file_identity"]["st_nlink"] != 1
        or qualification["file_identity"]["st_size"] != qualification["bytes"]
        or qualification["qualification"] != "qualified"
        or qualification["reason"] is not None
        or type(qualification["schema_version"]) is not int
        or qualification["schema_version"] != QUALIFICATION_SCHEMA_VERSION
    ):
        raise ValueError("prepared external qualification metadata is invalid")
    _validate_reviewer(
        qualification["reviewed_by"], label="prepared qualification reviewer"
    )
    _validate_absolute_path(
        qualification["path"], label="prepared external qualification"
    )
    qualification_parent = PurePosixPath(qualification["path"]).parent.as_posix()
    if any(
        _path_within(qualification_parent, root_path)
        or _path_within(root_path, qualification_parent)
        for root_path in (control_root, source_root)
    ):
        raise ValueError("prepared external qualification path is not external")
    if (
        qualification["file_identity"]["st_dev"],
        qualification["file_identity"]["st_ino"],
    ) == (
        pending["file_identity"]["st_dev"],
        pending["file_identity"]["st_ino"],
    ):
        raise ValueError("prepared qualification aliases the pending template")
    _validate_commit(
        qualification["required_source_commit"],
        label="prepared external qualification source commit",
    )
    _validate_sha256(
        qualification["workspace_source_manifest_sha256"],
        label="prepared external qualification source manifest",
    )
    if (
        qualification["required_source_commit"] != document["source"]["commit"]
        or qualification["workspace_source_manifest_sha256"]
        != document["source"]["workspace_source_manifest"]["sha256"]
    ):
        raise ValueError("prepared qualification and source identities differ")
    _validate_sha256(
        qualification["sha256"], label="prepared external qualification SHA-256"
    )

    _validate_source_files(
        document["selected_source_files"],
        corridor=corridor,
        label="prepared " + corridor,
    )
    selected = document["selected_input"]
    if not isinstance(selected, dict) or set(selected) != set(
        SELECTED_INPUT_KEYS[corridor]
    ):
        raise ValueError("prepared " + corridor + " selected input is ambiguous")
    reconstructed = {
        **copy.deepcopy(selected),
        "qualification": qualification["qualification"],
        "reason": qualification["reason"],
        "required_source_commit": qualification["required_source_commit"],
        "reviewed_by": qualification["reviewed_by"],
        "schema_version": qualification["schema_version"],
        "workspace_source_manifest_sha256": qualification[
            "workspace_source_manifest_sha256"
        ],
    }
    validate_qualified_overlay(reconstructed, PENDING_TEMPLATES[corridor], corridor)
    bundle_artifact = reconstructed["input_bundle"]["artifact_id"]
    if int(q_artifact) == int(bundle_artifact):
        raise ValueError("prepared qualification and bundle artifacts must differ")


def sha256_identity(payload: bytes) -> Dict[str, Any]:
    """Return the bounded byte identity used for templates and Q artifacts."""

    if not 0 < len(payload) <= MAX_RECORD_BYTES:
        raise ValueError("formal/fuzz JSON record exceeds its byte limit")
    return {"bytes": len(payload), "sha256": hashlib.sha256(payload).hexdigest()}
