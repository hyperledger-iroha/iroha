#!/usr/bin/env python3
"""Closed data contracts for an execution-disabled Nexus PR handoff.

This module deliberately contains no artifact transport, process launch, Cargo,
or network surface.  It validates the checked pending template and an external
qualified overlay, then describes the bounded handoff which a future isolated
executor may consume only after a separately reviewed schema change.
"""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import PurePosixPath
import stat
from typing import Any, Dict, Mapping, Sequence
import unicodedata


HANDOFF_SCHEMA_VERSION = 1
QUALIFICATION_SCHEMA_VERSION = 2
MAX_RECORD_BYTES = 128 * 1024
MAX_CONTRACT_SOURCE_BYTES = 4 * 1024 * 1024
MAX_LOCK_BYTES = 16 * 1024 * 1024
MAX_MEMBER_BYTES = 4 * 1024 * 1024 * 1024
MAX_TREE_BYTES = 64 * 1024 * 1024 * 1024
MAX_TREE_RECORDS = 250_000
MAX_BUNDLE_BYTES = 16 * 1024 * 1024 * 1024
MAX_ARTIFACT_ID = (1 << 63) - 1
REPOSITORY = "hyperledger/iroha"
PENDING_PATH = "ci/nexus_pr_qualification.json"
SUITES = ("cross-dataspace", "cross-lane")
REQUIRED_RUST_RELEASE = "1.93.1"
REQUIRED_HOST = "x86_64-unknown-linux-gnu"
QUALIFIED_REASON = (
    "Immutable offline inputs are independently qualified; execution remains "
    "unsupported until the disposable exact-source executor is reviewed."
)
# TODO: Replace this data-only blocker only after a separately reviewed kernel
# isolation attestation and executor require a new closed handoff schema.
KERNEL_BLOCKER = "kernel_write_isolation_unavailable"
BUNDLE_NAMES = {
    "cross-dataspace": "iroha-nexus-cross-dataspace-inputs-v1.zip",
    "cross-lane": "iroha-nexus-cross-lane-inputs-v1.zip",
}
TOOL_PATHS = {
    name: "toolchain/bin/" + name for name in ("cargo", "rustc", "rustdoc")
}
CONTRACTS: Dict[str, Dict[str, Any]] = {
    "cross-dataspace": {
        "expected_runs": 10,
        "filter": (
            "nexus::cross_dataspace_localnet::"
            "cross_dataspace_atomic_swap_is_all_or_nothing"
        ),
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
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
ARTIFACT_ID = re.compile(r"[1-9][0-9]{0,18}\Z")
REVIEW_VALUE = re.compile(r"[!-~]{1,256}\Z")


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

    if not 0 < len(payload) <= MAX_RECORD_BYTES:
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

    payload = (
        json.dumps(
            document,
            sort_keys=True,
            separators=(",", ":"),
            allow_nan=False,
        )
        + "\n"
    ).encode("utf-8")
    if not 0 < len(payload) <= MAX_RECORD_BYTES:
        raise ValueError("Nexus handoff exceeds its byte limit")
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
    # Case-folding is intentionally conservative: the handoff must remain
    # disjoint on both case-sensitive Linux and case-insensitive Darwin hosts.
    pure_path = PurePosixPath(unicodedata.normalize("NFC", path).casefold())
    pure_root = PurePosixPath(unicodedata.normalize("NFC", root).casefold())
    return pure_path == pure_root or pure_root in pure_path.parents


def _validate_tree(value: Any, *, label: str) -> None:
    if not isinstance(value, dict) or set(value) != {
        "bytes",
        "files",
        "records",
        "sha256",
    }:
        raise ValueError(label + " tree identity is ambiguous")
    _positive_int(value["bytes"], label=label + ".bytes", maximum=MAX_TREE_BYTES)
    files = _positive_int(
        value["files"], label=label + ".files", maximum=MAX_TREE_RECORDS
    )
    records = _positive_int(
        value["records"], label=label + ".records", maximum=MAX_TREE_RECORDS
    )
    if records < files:
        raise ValueError(label + " tree counts are inconsistent")
    _validate_sha256(value["sha256"], label=label + ".sha256")


def _validate_source_files(value: Any, *, label: str) -> None:
    if not isinstance(value, dict) or not value:
        raise ValueError(label + " source inventory is empty")
    previous = None
    windows_keys = set()
    for relative in sorted(value):
        if not isinstance(relative, str):
            raise ValueError(label + " source path is unsafe")
        pure = PurePosixPath(relative)
        if (
            not relative
            or "\\" in relative
            or pure.is_absolute()
            or pure.as_posix() != relative
            or any(part in {"", ".", ".."} for part in pure.parts)
        ):
            raise ValueError(label + " source path is unsafe")
        encoded = relative.encode("utf-8")
        if len(encoded) > 4096 or len(pure.parts) > 128:
            raise ValueError(label + " source path exceeds its bound")
        windows_key = relative.casefold().rstrip(" .")
        if windows_key in windows_keys:
            raise ValueError(label + " source paths collide")
        windows_keys.add(windows_key)
        if previous is not None and relative <= previous:
            raise ValueError(label + " source paths are not unique")
        previous = relative
        identity = value[relative]
        if not isinstance(identity, dict) or set(identity) != {"bytes", "sha256"}:
            raise ValueError(label + " source identity is ambiguous")
        _positive_int(
            identity["bytes"],
            label=label + " source bytes",
            maximum=MAX_CONTRACT_SOURCE_BYTES,
        )
        _validate_sha256(identity["sha256"], label=label + " source SHA-256")


def validate_pending_template(document: Dict[str, Any]) -> Dict[str, Any]:
    """Validate the exact closed schema of the checked pending template."""

    if set(document) != {"qualification", "reason", "schema_version", "suites"}:
        raise ValueError("pending Nexus template has ambiguous fields")
    if (
        type(document["schema_version"]) is not int
        or document["schema_version"] != QUALIFICATION_SCHEMA_VERSION
        or document["qualification"] != "pending"
        or not isinstance(document["reason"], str)
        or not document["reason"]
    ):
        raise ValueError("Nexus template must remain schema-v2 pending")
    suites = document["suites"]
    if not isinstance(suites, dict) or set(suites) != set(SUITES):
        raise ValueError("pending Nexus template must contain exactly both suites")
    for suite in SUITES:
        item = suites[suite]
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
            raise ValueError("pending " + suite + " qualification is ambiguous")
        if (
            item["required_source_commit"] is not None
            or item["reviewed_by"] is not None
            or item["workspace_source_manifest_sha256"] is not None
        ):
            raise ValueError("pending " + suite + " source identities must be null")
        if not _json_equal(item["contract"], CONTRACTS[suite]):
            raise ValueError("pending " + suite + " suite contract differs")
        if item["input_bundle"] != {
            "artifact_id": None,
            "bytes": None,
            "name": BUNDLE_NAMES[suite],
            "sha256": None,
        }:
            raise ValueError("pending " + suite + " bundle identities must be null")
        if item["cargo_lock"] != {"bytes": None, "sha256": None}:
            raise ValueError("pending " + suite + " Cargo.lock identity must be null")
        if item["cargo_cache"] != {
            "tree": {"bytes": None, "files": None, "records": None, "sha256": None}
        }:
            raise ValueError("pending " + suite + " Cargo cache identity must be null")
        tools = {
            name: {"bytes": None, "relative_path": relative, "sha256": None}
            for name, relative in TOOL_PATHS.items()
        }
        if item["toolchain"] != {
            "host": REQUIRED_HOST,
            "release": REQUIRED_RUST_RELEASE,
            "root": "toolchain",
            "tools": tools,
            "tree": {"bytes": None, "files": None, "records": None, "sha256": None},
        }:
            raise ValueError("pending " + suite + " toolchain identity differs")
        _validate_source_files(item["source_files"], label="pending " + suite)
    return document


def validate_qualified_overlay(
    document: Dict[str, Any], pending: Dict[str, Any]
) -> Dict[str, Any]:
    """Validate one external Q as the exact non-executable pending overlay."""

    validate_pending_template(pending)
    if set(document) != {"qualification", "reason", "schema_version", "suites"}:
        raise ValueError("external Nexus qualification has ambiguous fields")
    if (
        document["qualification"] != "qualified"
        or type(document["schema_version"]) is not int
        or document["schema_version"] != QUALIFICATION_SCHEMA_VERSION
        or document["reason"] != QUALIFIED_REASON
    ):
        raise ValueError("external Nexus qualification header is invalid")
    suites = document["suites"]
    if not isinstance(suites, dict) or set(suites) != set(SUITES):
        raise ValueError("external Nexus qualification must contain exactly both suites")
    artifact_ids = set()
    source_commits = set()
    source_manifests = set()
    reviewers = set()
    for suite in SUITES:
        item = suites[suite]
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
            raise ValueError("external " + suite + " qualification is ambiguous")
        expected = pending["suites"][suite]
        if not _json_equal(item["contract"], expected["contract"]):
            raise ValueError("external " + suite + " contract differs from pending")
        if not _json_equal(item["source_files"], expected["source_files"]):
            raise ValueError("external " + suite + " sources differ from pending")
        _validate_source_files(item["source_files"], label="external " + suite)

        source_commit = _validate_commit(
            item["required_source_commit"], label="external " + suite + " source commit"
        )
        source_manifest = _validate_sha256(
            item["workspace_source_manifest_sha256"],
            label="external " + suite + " source manifest",
        )
        reviewer = item["reviewed_by"]
        if not isinstance(reviewer, str) or REVIEW_VALUE.fullmatch(reviewer) is None:
            raise ValueError("external " + suite + " reviewer is invalid")
        source_commits.add(source_commit)
        source_manifests.add(source_manifest)
        reviewers.add(reviewer)

        bundle = item["input_bundle"]
        if not isinstance(bundle, dict) or set(bundle) != {
            "artifact_id",
            "bytes",
            "name",
            "sha256",
        }:
            raise ValueError("external " + suite + " bundle identity is ambiguous")
        artifact_ids.add(
            validate_artifact_id(
                bundle["artifact_id"], label="external " + suite + " bundle artifact"
            )
        )
        _positive_int(
            bundle["bytes"],
            label="external " + suite + " bundle bytes",
            maximum=MAX_BUNDLE_BYTES,
        )
        if bundle["name"] != BUNDLE_NAMES[suite]:
            raise ValueError("external " + suite + " bundle name differs")
        _validate_sha256(bundle["sha256"], label="external " + suite + " bundle SHA-256")

        lock = item["cargo_lock"]
        if not isinstance(lock, dict) or set(lock) != {"bytes", "sha256"}:
            raise ValueError("external " + suite + " Cargo.lock identity is ambiguous")
        _positive_int(
            lock["bytes"],
            label="external " + suite + " Cargo.lock bytes",
            maximum=MAX_LOCK_BYTES,
        )
        _validate_sha256(lock["sha256"], label="external " + suite + " Cargo.lock SHA-256")

        cache = item["cargo_cache"]
        if not isinstance(cache, dict) or set(cache) != {"tree"}:
            raise ValueError("external " + suite + " Cargo cache identity is ambiguous")
        _validate_tree(cache["tree"], label="external " + suite + " Cargo cache")

        toolchain = item["toolchain"]
        if not isinstance(toolchain, dict) or set(toolchain) != {
            "host",
            "release",
            "root",
            "tools",
            "tree",
        }:
            raise ValueError("external " + suite + " toolchain identity is ambiguous")
        if (
            toolchain["host"] != REQUIRED_HOST
            or toolchain["release"] != REQUIRED_RUST_RELEASE
            or toolchain["root"] != "toolchain"
        ):
            raise ValueError("external " + suite + " toolchain platform differs")
        _validate_tree(toolchain["tree"], label="external " + suite + " toolchain")
        tools = toolchain["tools"]
        if not isinstance(tools, dict) or set(tools) != set(TOOL_PATHS):
            raise ValueError("external " + suite + " tool identities are ambiguous")
        for name in sorted(TOOL_PATHS):
            tool = tools[name]
            if not isinstance(tool, dict) or set(tool) != {
                "bytes",
                "relative_path",
                "sha256",
            }:
                raise ValueError("external " + suite + " " + name + " identity is ambiguous")
            _positive_int(
                tool["bytes"],
                label="external " + suite + " " + name + " bytes",
                maximum=MAX_MEMBER_BYTES,
            )
            if tool["relative_path"] != TOOL_PATHS[name]:
                raise ValueError("external " + suite + " " + name + " path differs")
            _validate_sha256(
                tool["sha256"], label="external " + suite + " " + name + " SHA-256"
            )
    if len(artifact_ids) != len(SUITES):
        raise ValueError("external Nexus suites must use distinct bundle artifacts")
    if len(source_commits) != 1 or len(source_manifests) != 1 or len(reviewers) != 1:
        raise ValueError("external Nexus suites must share source and reviewer identity")
    return document


def source_manifest(document: Mapping[str, Any], *, label: str) -> Dict[str, Any]:
    """Validate and copy a complete source fingerprint document."""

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
        document["files"], label=label + " source files", maximum=MAX_TREE_RECORDS
    )
    if type(document["deleted"]) is not int or document["deleted"] != 0:
        raise ValueError(label + " exact source manifest must have zero deleted paths")
    digest = _validate_sha256(document["sha256"], label=label + " source SHA-256")
    return {"bytes": bytes_value, "deleted": 0, "files": files, "sha256": digest}


def build_handoff(
    *,
    suite: str,
    control: Dict[str, Any],
    source: Dict[str, Any],
    pending_identity: Dict[str, Any],
    qualification_identity: Dict[str, Any],
    qualified: Dict[str, Any],
) -> Dict[str, Any]:
    """Build one closed, explicitly non-executable handoff document."""

    if suite not in SUITES:
        raise ValueError("unknown Nexus suite")
    selected = qualified["suites"][suite]
    document = {
        "blockers": [KERNEL_BLOCKER],
        "cargo_started": False,
        "control": control,
        "external_qualification": {
            **qualification_identity,
            "qualification": "qualified",
            "reason": qualified["reason"],
            "required_source_commit": selected["required_source_commit"],
            "reviewed_by": selected["reviewed_by"],
            "schema_version": qualified["schema_version"],
            "workspace_source_manifest_sha256": selected[
                "workspace_source_manifest_sha256"
            ],
        },
        "handoff": "prepared",
        "network_started": False,
        "pending_template": pending_identity,
        "repository": REPOSITORY,
        "schema_version": HANDOFF_SCHEMA_VERSION,
        "selected_suite": {
            "contract": selected["contract"],
            "input_bundle": selected["input_bundle"],
            "source_files": selected["source_files"],
        },
        "source": source,
        "status": "blocked",
        "suite": suite,
        "test_started": False,
        "tools_resolved": False,
        "workload_started": False,
    }
    validate_handoff(document)
    return document


def validate_handoff(document: Dict[str, Any]) -> None:
    """Validate the schema and fail-closed state of one prepared handoff."""

    if set(document) != {
        "blockers",
        "cargo_started",
        "control",
        "external_qualification",
        "handoff",
        "network_started",
        "pending_template",
        "repository",
        "schema_version",
        "selected_suite",
        "source",
        "status",
        "suite",
        "test_started",
        "tools_resolved",
        "workload_started",
    }:
        raise ValueError("prepared Nexus handoff has ambiguous fields")
    if (
        type(document["schema_version"]) is not int
        or document["schema_version"] != HANDOFF_SCHEMA_VERSION
        or document["handoff"] != "prepared"
        or document["status"] != "blocked"
        or document["blockers"] != [KERNEL_BLOCKER]
        or document["repository"] != REPOSITORY
        or document["suite"] not in SUITES
    ):
        raise ValueError("prepared Nexus handoff header is invalid")
    for field in (
        "cargo_started",
        "network_started",
        "test_started",
        "tools_resolved",
        "workload_started",
    ):
        if document[field] is not False:
            raise ValueError("prepared Nexus handoff may not enable child activity")

    def file_identity(value: Any, *, label: str) -> None:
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

    def root(value: Any, *, label: str) -> None:
        if not isinstance(value, dict) or set(value) != {
            "commit",
            "root",
            "root_identity",
            "workspace_source_manifest",
        }:
            raise ValueError(label + " root identity is ambiguous")
        _validate_commit(value["commit"], label=label + " commit")
        _validate_absolute_path(value["root"], label=label + " root")
        file_identity(value["root_identity"], label=label + " root")
        if (
            not stat.S_ISDIR(value["root_identity"]["st_mode"])
            or value["root_identity"]["st_nlink"] <= 0
        ):
            raise ValueError(label + " root identity is not a live directory")
        source_manifest(value["workspace_source_manifest"], label=label)

    root(document["control"], label="prepared control")
    root(document["source"], label="prepared source")
    control_root = document["control"]["root"]
    source_root = document["source"]["root"]
    control_root_identity = document["control"]["root_identity"]
    source_root_identity = document["source"]["root_identity"]
    if (
        _path_within(control_root, source_root)
        or _path_within(source_root, control_root)
        or (
            control_root_identity["st_dev"],
            control_root_identity["st_ino"],
        )
        == (
            source_root_identity["st_dev"],
            source_root_identity["st_ino"],
        )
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
        maximum=MAX_RECORD_BYTES,
    )
    file_identity(pending["file_identity"], label="prepared pending template")
    if (
        not stat.S_ISREG(pending["file_identity"]["st_mode"])
        or pending["file_identity"]["st_nlink"] != 1
        or pending["file_identity"]["st_size"] != pending["bytes"]
    ):
        raise ValueError("prepared pending template file identity differs")
    if pending["relative_path"] != PENDING_PATH:
        raise ValueError("prepared pending template path differs")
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
    validate_artifact_id(
        qualification["artifact_id"], label="prepared qualification artifact"
    )
    _positive_int(
        qualification["bytes"],
        label="prepared qualification bytes",
        maximum=MAX_RECORD_BYTES,
    )
    file_identity(
        qualification["file_identity"], label="prepared external qualification"
    )
    if (
        not stat.S_ISREG(qualification["file_identity"]["st_mode"])
        or qualification["file_identity"]["st_nlink"] != 1
        or qualification["file_identity"]["st_size"]
        != qualification["bytes"]
    ):
        raise ValueError("prepared external qualification file identity differs")
    if (
        qualification["qualification"] != "qualified"
        or qualification["reason"] != QUALIFIED_REASON
        or type(qualification["schema_version"]) is not int
        or qualification["schema_version"] != QUALIFICATION_SCHEMA_VERSION
        or not isinstance(qualification["reviewed_by"], str)
        or REVIEW_VALUE.fullmatch(qualification["reviewed_by"]) is None
    ):
        raise ValueError("prepared external qualification metadata is invalid")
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
    selected = document["selected_suite"]
    if not isinstance(selected, dict) or set(selected) != {
        "contract",
        "input_bundle",
        "source_files",
    }:
        raise ValueError("prepared Nexus selected suite is ambiguous")
    if not _json_equal(selected["contract"], CONTRACTS[document["suite"]]):
        raise ValueError("prepared Nexus selected contract differs")
    _validate_source_files(selected["source_files"], label="prepared Nexus")
    bundle = selected["input_bundle"]
    if not isinstance(bundle, dict) or set(bundle) != {
        "artifact_id",
        "bytes",
        "name",
        "sha256",
    }:
        raise ValueError("prepared Nexus selected bundle is ambiguous")
    validate_artifact_id(bundle["artifact_id"], label="prepared Nexus bundle")
    if bundle["artifact_id"] == qualification["artifact_id"]:
        raise ValueError("prepared qualification and suite artifacts must differ")
    _positive_int(bundle["bytes"], label="prepared Nexus bundle bytes", maximum=MAX_BUNDLE_BYTES)
    if bundle["name"] != BUNDLE_NAMES[document["suite"]]:
        raise ValueError("prepared Nexus bundle name differs")
    _validate_sha256(bundle["sha256"], label="prepared Nexus bundle SHA-256")


def sha256_identity(payload: bytes) -> Dict[str, Any]:
    """Return the bounded byte identity used for templates and Q artifacts."""

    if not 0 < len(payload) <= MAX_RECORD_BYTES:
        raise ValueError("Nexus JSON record exceeds its byte limit")
    return {"bytes": len(payload), "sha256": hashlib.sha256(payload).hexdigest()}
