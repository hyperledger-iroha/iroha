#!/usr/bin/env python3
"""Validate the frozen source provenance of the build-efficiency donor.

The checked-in manifest is useful without the donor checkout: its default mode
strictly validates the schema, canonical JSON encoding, per-entry inventory,
aggregate counters, relationship facts, and whole-document self-seal.  Passing
``--donor-root`` additionally rebuilds the snapshot from a live Git worktree
with global/system Git configuration disabled and requires an exact match.

The selected path set is the union of the donor HEAD tree, the current index,
and non-ignored untracked paths.  Retaining the HEAD tree is intentional: a
path removed from the index is still represented by a ``deleted`` row, so a
staged deletion cannot disappear from the provenance inventory.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from typing import Any


SCHEMA = "iroha.build-efficiency-donor-provenance.v1"
EXPECTED_DONOR_HEAD = "d130c985b46ff8beb99c20b25b36bbdeb506e4c9"
COMPARISON_COMMIT = "d248cbd127b0188282b761c85239a62c0c4c3d80"
EXPECTED_MERGE_BASE = EXPECTED_DONOR_HEAD
COMPARISON_IS_ANCESTOR_OF_DONOR_HEAD = False
DONOR_HEAD_IS_ANCESTOR_OF_COMPARISON = True
OBJECT_FORMAT = "sha1"
SELECTION = "head-tree+index+nonignored-untracked-with-deletions-v1"
STATUS_FORMAT = "porcelain-v1-z-no-renames-untracked-all-submodules-none"
ROW_CANONICALIZATION = "sorted-path-compact-sorted-key-utf8-json-lines-v1"
SEAL_CANONICALIZATION = "compact-sorted-key-utf8-json-plus-lf-without-seal-v1"
DEFAULT_MANIFEST = (
    Path(__file__).resolve().parents[1]
    / "ci"
    / "build_efficiency_donor_provenance.json"
)
REPOSITORY_ROOT = Path(__file__).resolve().parents[1]
LIVE_EXTRACTED_ASSET_PATHS = (
    "crates/build-support/src/bin/fixtures/v1/da-report-01.json",
    "crates/build-support/src/bin/fixtures/v1/da-report-02.json",
    "crates/iroha_cli/src/commands/fixtures/v1/connect-01.json",
    "crates/iroha_cli/src/fixtures/v1/offline-01.json",
    "crates/iroha_cli/src/fixtures/v1/offline-02.json",
    "crates/iroha_config/tests/fixtures/v1/autoscale-01.toml",
    "crates/iroha_config/tests/fixtures/v1/autoscale-02.toml",
    "crates/iroha_config/tests/fixtures/v1/autoscale-03.toml",
    "crates/iroha_config/tests/fixtures/v1/autoscale-04.toml",
    "crates/iroha_config/tests/fixtures/v1/autoscale-05.toml",
    "crates/iroha_config/tests/fixtures/v1/autoscale-06.toml",
    "crates/iroha_config/tests/fixtures/v1/autoscale-07.toml",
    "crates/iroha_config/tests/fixtures/v1/autoscale-08.toml",
    "crates/iroha_config/tests/fixtures/v1/autoscale-09.toml",
    "crates/iroha_config/tests/fixtures/v1/peers-pop-01.toml",
    "crates/iroha_config/tests/fixtures/v1/peers-pop-02.toml",
    "crates/iroha_config/tests/fixtures/v1/peers-pop-03.toml",
    "crates/iroha_config/tests/fixtures/v1/peers-pop-04.toml",
    "crates/kotodama_lang/src/ir/test_sources/named_struct_literal_evaluates_fields_in_source_order_before_layout_1.ko",
    "crates/kotodama_lang/src/ir/test_sources/named_struct_literal_lowers_in_declaration_order_1.ko",
    "crates/kotodama_lang/src/ir/test_sources/wrapping_builtins_have_distinct_ir_1.ko",
    "crates/norito/src/core/fixtures/v1/crc64-01.c",
    "crates/norito/tests/fixtures/v1/schema-01.json",
    "crates/sorafs_car/src/fixtures/v1/trustless-01.toml",
    "crates/sorafs_car/tests/fixtures/v1/capacity-01.json",
    "crates/sorafs_car/tests/fixtures/v1/capacity-02.json",
    "crates/sorafs_car/tests/fixtures/v1/capacity-03.json",
    "crates/sorafs_car/tests/fixtures/v1/capacity-04.json",
    "scripts/fastpq/src/bin/fixtures/v1/metal-01.json",
    "tools/soradns-resolver/src/fixtures/v1/resolver-01.json.in",
    "tools/soradns-resolver/src/fixtures/v1/resolver-02.json.in",
    "tools/soradns-resolver/src/fixtures/v1/resolver-03.json.in",
    "tools/soradns-resolver/src/fixtures/v1/resolver-04.json.in",
    "tools/soradns-resolver/src/fixtures/v1/resolver-05.json.in",
    "tools/soradns-resolver/src/fixtures/v1/resolver-06.json.in",
    "xtask/src/fixtures/v1/agenda-01.json",
    "xtask/src/fixtures/v1/agenda-02.json",
    "xtask/src/fixtures/v1/gar-01.json.in",
    "xtask/src/fixtures/v1/gar-02.json.in",
    "xtask/src/fixtures/v1/sns-01.json",
    "xtask/src/fixtures/v1/sns-02.json",
    "xtask/tests/fixtures/v1/wycheproof-01.json.in",
)
SHA256_PATTERN = re.compile(r"[0-9a-f]{64}\Z")
OID_PATTERN = re.compile(r"[0-9a-f]{40}\Z")
EMPTY_SHA256 = hashlib.sha256(b"").hexdigest()

ROOT_FIELDS = frozenset(
    {"schema", "donor", "comparison", "git_status", "inventory", "seal"}
)
DONOR_FIELDS = frozenset({"head", "object_format", "selection"})
COMPARISON_FIELDS = frozenset(
    {
        "commit",
        "commit_is_ancestor_of_donor_head",
        "donor_head_is_ancestor_of_commit",
        "merge_base",
    }
)
STATUS_FIELDS = frozenset({"format", "bytes", "sha256"})
INVENTORY_FIELDS = frozenset(
    {"canonicalization", "count", "bytes", "sha256", "rows"}
)
ROW_FIELDS = frozenset({"path", "kind", "executable", "bytes", "sha256"})
SEAL_FIELDS = frozenset({"canonicalization", "sha256"})
ROW_KINDS = frozenset({"file", "symlink", "gitlink", "deleted"})


class ProvenanceError(RuntimeError):
    """One malformed manifest, Git failure, or live provenance mismatch."""


def _exact_fields(value: Any, fields: frozenset[str], label: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ProvenanceError(f"{label} must be a JSON object")
    actual = set(value)
    if actual != fields:
        raise ProvenanceError(
            f"{label} fields are not exact: missing={sorted(fields - actual)!r}, "
            f"unexpected={sorted(actual - fields)!r}"
        )
    return value


def _non_negative_int(value: Any, label: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise ProvenanceError(f"{label} must be a non-negative integer")
    return value


def _sha256(value: Any, label: str) -> str:
    if not isinstance(value, str) or SHA256_PATTERN.fullmatch(value) is None:
        raise ProvenanceError(f"{label} must be a lowercase SHA-256 digest")
    return value


def _oid(value: Any, label: str) -> str:
    if not isinstance(value, str) or OID_PATTERN.fullmatch(value) is None:
        raise ProvenanceError(f"{label} must be a lowercase SHA-1 object ID")
    return value


def _canonical_path(value: Any, label: str) -> str:
    if not isinstance(value, str):
        raise ProvenanceError(f"{label} must be a UTF-8 path string")
    try:
        encoded = value.encode("utf-8", errors="strict")
    except UnicodeError as error:
        raise ProvenanceError(f"{label} must be strict UTF-8") from error
    normalized = PurePosixPath(value)
    if (
        not encoded
        or "\x00" in value
        or normalized.is_absolute()
        or value != normalized.as_posix()
        or any(part in ("", ".", "..") for part in normalized.parts)
    ):
        raise ProvenanceError(f"{label} is not a canonical repository-relative path")
    return value


def _canonical_compact_bytes(value: Any) -> bytes:
    return (
        json.dumps(
            value,
            ensure_ascii=False,
            allow_nan=False,
            sort_keys=True,
            separators=(",", ":"),
        )
        + "\n"
    ).encode("utf-8")


def canonical_manifest_bytes(value: dict[str, Any]) -> bytes:
    """Return the sole accepted checked-in encoding for the manifest."""

    return (
        json.dumps(
            value,
            ensure_ascii=False,
            allow_nan=False,
            sort_keys=True,
            indent=2,
        )
        + "\n"
    ).encode("utf-8")


def _row_stream(rows: list[dict[str, Any]]) -> bytes:
    return b"".join(_canonical_compact_bytes(row) for row in rows)


def _seal_digest(value: dict[str, Any]) -> str:
    unsealed = {key: item for key, item in value.items() if key != "seal"}
    return hashlib.sha256(_canonical_compact_bytes(unsealed)).hexdigest()


def add_self_seal(value: dict[str, Any]) -> dict[str, Any]:
    """Return ``value`` with a canonical digest over every non-seal field."""

    sealed = dict(value)
    sealed["seal"] = {
        "canonicalization": SEAL_CANONICALIZATION,
        "sha256": _seal_digest(sealed),
    }
    return sealed


def expected_comparison() -> dict[str, Any]:
    """Return the reviewed relationship between d248 and the donor HEAD."""

    return {
        "commit": COMPARISON_COMMIT,
        "commit_is_ancestor_of_donor_head": (
            COMPARISON_IS_ANCESTOR_OF_DONOR_HEAD
        ),
        "donor_head_is_ancestor_of_commit": (
            DONOR_HEAD_IS_ANCESTOR_OF_COMPARISON
        ),
        "merge_base": EXPECTED_MERGE_BASE,
    }


def validate_manifest(value: Any) -> dict[str, Any]:
    """Validate schema, fixed facts, row aggregates, and the document seal."""

    root = _exact_fields(value, ROOT_FIELDS, "manifest")
    if root["schema"] != SCHEMA:
        raise ProvenanceError(f"manifest schema must be exactly {SCHEMA!r}")

    donor = _exact_fields(root["donor"], DONOR_FIELDS, "donor")
    if donor != {
        "head": EXPECTED_DONOR_HEAD,
        "object_format": OBJECT_FORMAT,
        "selection": SELECTION,
    }:
        raise ProvenanceError("donor identity or selection policy is not exact")

    comparison = _exact_fields(
        root["comparison"], COMPARISON_FIELDS, "comparison"
    )
    if comparison != expected_comparison():
        raise ProvenanceError(
            "comparison facts are not exact; d248 is not an ancestor of the donor HEAD"
        )

    git_status = _exact_fields(root["git_status"], STATUS_FIELDS, "git_status")
    if git_status["format"] != STATUS_FORMAT:
        raise ProvenanceError("git_status.format is not exact")
    _non_negative_int(git_status["bytes"], "git_status.bytes")
    _sha256(git_status["sha256"], "git_status.sha256")

    inventory = _exact_fields(root["inventory"], INVENTORY_FIELDS, "inventory")
    if inventory["canonicalization"] != ROW_CANONICALIZATION:
        raise ProvenanceError("inventory.canonicalization is not exact")
    rows = inventory["rows"]
    if not isinstance(rows, list) or not rows:
        raise ProvenanceError("inventory.rows must be a non-empty JSON array")

    previous_path: str | None = None
    source_bytes = 0
    for index, raw_row in enumerate(rows):
        row = _exact_fields(raw_row, ROW_FIELDS, f"inventory.rows[{index}]")
        path = _canonical_path(row["path"], f"inventory.rows[{index}].path")
        if previous_path is not None and path.encode("utf-8") <= previous_path.encode(
            "utf-8"
        ):
            raise ProvenanceError(
                "inventory rows must have unique paths in ascending UTF-8 byte order"
            )
        previous_path = path

        kind = row["kind"]
        if kind not in ROW_KINDS:
            raise ProvenanceError(f"inventory.rows[{index}].kind is unsupported")
        if not isinstance(row["executable"], bool):
            raise ProvenanceError(
                f"inventory.rows[{index}].executable must be a boolean"
            )
        byte_count = _non_negative_int(
            row["bytes"], f"inventory.rows[{index}].bytes"
        )
        _sha256(row["sha256"], f"inventory.rows[{index}].sha256")
        if kind != "file" and row["executable"]:
            raise ProvenanceError(
                f"inventory.rows[{index}] only regular files may be executable"
            )
        if kind == "deleted" and (
            byte_count != 0 or row["sha256"] != EMPTY_SHA256
        ):
            raise ProvenanceError(
                f"inventory.rows[{index}] deleted rows must bind empty bytes"
            )
        if kind == "gitlink" and byte_count != 40:
            raise ProvenanceError(
                f"inventory.rows[{index}] gitlink payloads must be 40 ASCII bytes"
            )
        source_bytes += byte_count

    expected_count = _non_negative_int(inventory["count"], "inventory.count")
    if expected_count != len(rows):
        raise ProvenanceError(
            f"inventory.count is {expected_count}, expected {len(rows)}"
        )
    expected_bytes = _non_negative_int(inventory["bytes"], "inventory.bytes")
    if expected_bytes != source_bytes:
        raise ProvenanceError(
            f"inventory.bytes is {expected_bytes}, expected {source_bytes}"
        )
    expected_digest = hashlib.sha256(_row_stream(rows)).hexdigest()
    if _sha256(inventory["sha256"], "inventory.sha256") != expected_digest:
        raise ProvenanceError("inventory.sha256 does not match the canonical row stream")

    seal = _exact_fields(root["seal"], SEAL_FIELDS, "seal")
    if seal["canonicalization"] != SEAL_CANONICALIZATION:
        raise ProvenanceError("seal.canonicalization is not exact")
    if _sha256(seal["sha256"], "seal.sha256") != _seal_digest(root):
        raise ProvenanceError("seal.sha256 does not match the canonical manifest payload")
    return root


def _reject_constant(value: str) -> Any:
    raise ProvenanceError(f"manifest contains forbidden JSON constant {value!r}")


def _strict_object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ProvenanceError(f"manifest contains duplicate field {key!r}")
        result[key] = value
    return result


def load_manifest(path: Path) -> dict[str, Any]:
    """Load one regular, non-symbolic, canonically encoded manifest."""

    try:
        metadata = path.lstat()
    except OSError as error:
        raise ProvenanceError(f"manifest is unavailable: {path}") from error
    if stat.S_ISLNK(metadata.st_mode) or not stat.S_ISREG(metadata.st_mode):
        raise ProvenanceError("manifest must be a regular non-symbolic file")
    raw = path.read_bytes()
    try:
        text = raw.decode("utf-8", errors="strict")
        value = json.loads(
            text,
            object_pairs_hook=_strict_object,
            parse_constant=_reject_constant,
        )
    except (UnicodeError, json.JSONDecodeError) as error:
        raise ProvenanceError(f"manifest is not strict UTF-8 JSON: {error}") from error
    manifest = validate_manifest(value)
    if raw != canonical_manifest_bytes(manifest):
        raise ProvenanceError("manifest JSON encoding is not canonical")
    return manifest


def _git_executable() -> Path:
    discovered = shutil.which("git")
    if discovered is None:
        raise ProvenanceError("Git is unavailable")
    executable = Path(discovered).resolve(strict=True)
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise ProvenanceError(f"Git executable is invalid: {executable}")
    return executable


def _git_environment() -> dict[str, str]:
    environment = {
        key: value for key, value in os.environ.items() if not key.startswith("GIT_")
    }
    environment.update(
        {
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_OPTIONAL_LOCKS": "0",
            "GIT_PAGER": "cat",
            "GIT_TERMINAL_PROMPT": "0",
            "LANG": "C.UTF-8",
            "LC_ALL": "C.UTF-8",
        }
    )
    return environment


GIT_CONFIG_ARGS = (
    "-c",
    f"core.excludesFile={os.devnull}",
    "-c",
    f"core.attributesFile={os.devnull}",
    "-c",
    "core.fileMode=true",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.preloadIndex=false",
    "-c",
    "core.untrackedCache=false",
    "-c",
    "diff.ignoreSubmodules=none",
    "-c",
    "status.relativePaths=true",
    "-c",
    "status.renames=false",
    "-c",
    "status.showUntrackedFiles=all",
    "-c",
    "submodule.recurse=false",
)


def _git(
    root: Path,
    *arguments: str,
    accepted: tuple[int, ...] = (0,),
) -> subprocess.CompletedProcess[bytes]:
    command = [
        str(_git_executable()),
        *GIT_CONFIG_ARGS,
        "-C",
        str(root),
        *arguments,
    ]
    result = subprocess.run(
        command,
        check=False,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=_git_environment(),
    )
    if result.returncode not in accepted:
        detail = result.stderr.decode("utf-8", errors="replace").strip()
        raise ProvenanceError(
            f"closed Git command failed ({result.returncode}): "
            f"{' '.join(arguments)}: {detail}"
        )
    return result


def _ascii_line(value: bytes, label: str) -> str:
    try:
        decoded = value.decode("ascii", errors="strict").strip()
    except UnicodeError as error:
        raise ProvenanceError(f"{label} is not ASCII") from error
    return decoded


def _decode_path(value: bytes, label: str) -> str:
    try:
        decoded = value.decode("utf-8", errors="strict")
    except UnicodeError as error:
        raise ProvenanceError(f"{label} is not strict UTF-8") from error
    return _canonical_path(decoded, label)


def _tree_entries(root: Path, head: str) -> dict[str, tuple[str, str]]:
    output = _git(
        root, "ls-tree", "-r", "-z", "--full-tree", head
    ).stdout
    entries: dict[str, tuple[str, str]] = {}
    for index, record in enumerate(output.split(b"\0")):
        if not record:
            continue
        try:
            metadata, raw_path = record.split(b"\t", 1)
            mode, object_kind, raw_oid = metadata.split(b" ", 2)
        except ValueError as error:
            raise ProvenanceError("Git returned a malformed HEAD tree record") from error
        if object_kind not in (b"blob", b"commit"):
            raise ProvenanceError("Git returned an unsupported HEAD tree object")
        path = _decode_path(raw_path, f"HEAD tree path {index}")
        parsed_mode = _ascii_line(mode, f"HEAD tree mode for {path}")
        oid = _oid(_ascii_line(raw_oid, f"HEAD tree object for {path}"), path)
        if path in entries:
            raise ProvenanceError(f"HEAD tree contains duplicate path {path!r}")
        entries[path] = (parsed_mode, oid)
    return entries


def _index_entries(root: Path) -> dict[str, tuple[str, str]]:
    output = _git(root, "ls-files", "--stage", "--full-name", "-z").stdout
    entries: dict[str, tuple[str, str]] = {}
    for index, record in enumerate(output.split(b"\0")):
        if not record:
            continue
        try:
            metadata, raw_path = record.split(b"\t", 1)
            mode, raw_oid, stage = metadata.split(b" ", 2)
        except ValueError as error:
            raise ProvenanceError("Git returned a malformed index record") from error
        path = _decode_path(raw_path, f"index path {index}")
        if stage != b"0":
            raise ProvenanceError(f"unmerged index entry is unsupported: {path}")
        parsed_mode = _ascii_line(mode, f"index mode for {path}")
        oid = _oid(_ascii_line(raw_oid, f"index object for {path}"), path)
        if path in entries:
            raise ProvenanceError(f"index contains duplicate path {path!r}")
        entries[path] = (parsed_mode, oid)
    return entries


def _untracked_paths(root: Path) -> set[str]:
    output = _git(
        root,
        "ls-files",
        "--others",
        "--exclude-standard",
        "--full-name",
        "-z",
    ).stdout
    paths: set[str] = set()
    for index, raw_path in enumerate(output.split(b"\0")):
        if not raw_path:
            continue
        path = _decode_path(raw_path, f"untracked path {index}")
        if path in paths:
            raise ProvenanceError(f"Git returned duplicate untracked path {path!r}")
        paths.add(path)
    return paths


def _identity(metadata: os.stat_result) -> tuple[int, ...]:
    return (
        metadata.st_dev,
        metadata.st_ino,
        metadata.st_mode,
        metadata.st_size,
        metadata.st_mtime_ns,
        metadata.st_ctime_ns,
    )


def _deleted_row(path: str) -> dict[str, Any]:
    return {
        "path": path,
        "kind": "deleted",
        "executable": False,
        "bytes": 0,
        "sha256": EMPTY_SHA256,
    }


def _payload_row(path: str, kind: str, executable: bool, payload: bytes) -> dict[str, Any]:
    return {
        "path": path,
        "kind": kind,
        "executable": executable,
        "bytes": len(payload),
        "sha256": hashlib.sha256(payload).hexdigest(),
    }


def _regular_row(full_path: bytes, path: str) -> dict[str, Any]:
    flags = os.O_RDONLY
    if hasattr(os, "O_BINARY"):
        flags |= os.O_BINARY
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        descriptor = os.open(full_path, flags)
    except OSError as error:
        raise ProvenanceError(f"failed to open selected source file {path!r}") from error
    try:
        before = os.fstat(descriptor)
        if not stat.S_ISREG(before.st_mode):
            raise ProvenanceError(f"selected source changed type while reading: {path}")
        digest = hashlib.sha256()
        byte_count = 0
        while True:
            chunk = os.read(descriptor, 1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
            byte_count += len(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    if _identity(before) != _identity(after):
        raise ProvenanceError(f"selected source changed while reading: {path}")
    try:
        final = os.lstat(full_path)
    except OSError as error:
        raise ProvenanceError(f"selected source disappeared while reading: {path}") from error
    if _identity(before) != _identity(final):
        raise ProvenanceError(f"selected source was replaced while reading: {path}")
    return {
        "path": path,
        "kind": "file",
        "executable": bool(before.st_mode & 0o111),
        "bytes": byte_count,
        "sha256": digest.hexdigest(),
    }


def validate_live_extracted_assets(
    manifest: dict[str, Any], repository_root: Path
) -> None:
    """Require each restored include asset to match its authenticated donor row."""

    rows = {row["path"]: row for row in manifest["inventory"]["rows"]}
    root_bytes = os.fsencode(repository_root.resolve(strict=True))
    for path in LIVE_EXTRACTED_ASSET_PATHS:
        expected = rows.get(path)
        if expected is None:
            raise ProvenanceError(
                f"donor manifest does not authenticate restored include asset {path!r}"
            )
        if expected["kind"] != "file":
            raise ProvenanceError(
                f"restored include asset {path!r} is not a donor regular file"
            )
        raw_path = path.encode("utf-8")
        full_path = os.path.join(root_bytes, *raw_path.split(b"/"))
        actual = _regular_row(full_path, path)
        if actual != expected:
            raise ProvenanceError(
                f"restored include asset does not match donor manifest: {path!r}; "
                f"expected bytes={expected['bytes']} sha256={expected['sha256']}, "
                f"actual bytes={actual['bytes']} sha256={actual['sha256']}"
            )


def _worktree_row(
    root_bytes: bytes,
    path: str,
    *,
    index_entry: tuple[str, str] | None,
    source_selected: bool,
) -> dict[str, Any]:
    if not source_selected:
        return _deleted_row(path)
    raw_path = path.encode("utf-8")
    full_path = os.path.join(root_bytes, *raw_path.split(b"/"))
    try:
        before = os.lstat(full_path)
    except FileNotFoundError:
        return _deleted_row(path)
    except OSError as error:
        raise ProvenanceError(f"failed to inspect selected source path {path!r}") from error

    if stat.S_ISREG(before.st_mode):
        return _regular_row(full_path, path)
    if stat.S_ISLNK(before.st_mode):
        try:
            target = os.readlink(full_path)
            after = os.lstat(full_path)
        except OSError as error:
            raise ProvenanceError(f"failed to read selected symlink {path!r}") from error
        if _identity(before) != _identity(after):
            raise ProvenanceError(f"selected symlink changed while reading: {path}")
        payload = os.fsencode(target) if isinstance(target, str) else target
        return _payload_row(path, "symlink", False, payload)
    if stat.S_ISDIR(before.st_mode) and index_entry is not None:
        mode, oid = index_entry
        if mode == "160000":
            after = os.lstat(full_path)
            if _identity(before) != _identity(after):
                raise ProvenanceError(f"selected gitlink changed while reading: {path}")
            return _payload_row(path, "gitlink", False, oid.encode("ascii"))
    raise ProvenanceError(f"selected source path has unsupported file type: {path}")


def _inventory(root: Path, head: str) -> dict[str, Any]:
    head_entries = _tree_entries(root, head)
    index_entries = _index_entries(root)
    untracked = _untracked_paths(root)
    selected = sorted(
        set(head_entries) | set(index_entries) | untracked,
        key=lambda path: path.encode("utf-8"),
    )
    root_bytes = os.fsencode(root)
    rows = [
        _worktree_row(
            root_bytes,
            path,
            index_entry=index_entries.get(path),
            source_selected=path in index_entries or path in untracked,
        )
        for path in selected
    ]
    return {
        "canonicalization": ROW_CANONICALIZATION,
        "count": len(rows),
        "bytes": sum(row["bytes"] for row in rows),
        "sha256": hashlib.sha256(_row_stream(rows)).hexdigest(),
        "rows": rows,
    }


def _status(root: Path) -> bytes:
    return _git(
        root,
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=none",
        "--no-renames",
    ).stdout


def _is_ancestor(root: Path, ancestor: str, descendant: str) -> bool:
    result = _git(
        root,
        "merge-base",
        "--is-ancestor",
        ancestor,
        descendant,
        accepted=(0, 1),
    )
    return result.returncode == 0


def _validate_root(root: Path) -> None:
    top = _git(root, "rev-parse", "--show-toplevel").stdout
    try:
        discovered = Path(top.decode("utf-8", errors="strict").strip()).resolve(
            strict=True
        )
    except (UnicodeError, OSError) as error:
        raise ProvenanceError("Git returned an invalid worktree root") from error
    if discovered != root:
        raise ProvenanceError("--donor-root must name the exact Git worktree root")


def capture_live_manifest(root: Path) -> dict[str, Any]:
    """Capture one live donor snapshot without changing its worktree or index."""

    root = root.resolve(strict=True)
    _validate_root(root)
    head_before = _ascii_line(
        _git(root, "rev-parse", "--verify", "HEAD").stdout,
        "donor HEAD",
    )
    _oid(head_before, "donor HEAD")
    if head_before != EXPECTED_DONOR_HEAD:
        raise ProvenanceError(
            f"donor HEAD is {head_before}, expected {EXPECTED_DONOR_HEAD}"
        )
    object_format = _ascii_line(
        _git(root, "rev-parse", "--show-object-format").stdout,
        "donor object format",
    )
    if object_format != OBJECT_FORMAT:
        raise ProvenanceError(
            f"donor object format is {object_format!r}, expected {OBJECT_FORMAT!r}"
        )
    _git(root, "cat-file", "-e", f"{COMPARISON_COMMIT}^{{commit}}")

    comparison = {
        "commit": COMPARISON_COMMIT,
        "commit_is_ancestor_of_donor_head": _is_ancestor(
            root, COMPARISON_COMMIT, head_before
        ),
        "donor_head_is_ancestor_of_commit": _is_ancestor(
            root, head_before, COMPARISON_COMMIT
        ),
        "merge_base": _ascii_line(
            _git(root, "merge-base", head_before, COMPARISON_COMMIT).stdout,
            "donor/comparison merge base",
        ),
    }
    if comparison != expected_comparison():
        raise ProvenanceError(
            "live donor relationship differs from the reviewed facts; "
            "d248 must remain a non-ancestor of the donor HEAD"
        )

    status_before = _status(root)
    inventory = _inventory(root, head_before)
    status_after = _status(root)
    head_after = _ascii_line(
        _git(root, "rev-parse", "--verify", "HEAD").stdout,
        "donor HEAD after capture",
    )
    if head_after != head_before or status_after != status_before:
        raise ProvenanceError("donor Git state changed while provenance was captured")

    return add_self_seal(
        {
            "schema": SCHEMA,
            "donor": {
                "head": head_before,
                "object_format": object_format,
                "selection": SELECTION,
            },
            "comparison": comparison,
            "git_status": {
                "format": STATUS_FORMAT,
                "bytes": len(status_before),
                "sha256": hashlib.sha256(status_before).hexdigest(),
            },
            "inventory": inventory,
        }
    )


def stable_live_manifest(root: Path) -> dict[str, Any]:
    """Require two identical captures so content-only concurrent edits fail."""

    first = capture_live_manifest(root)
    second = capture_live_manifest(root)
    if first != second:
        raise ProvenanceError("donor source changed between provenance captures")
    return validate_manifest(first)


def _live_difference(expected: dict[str, Any], actual: dict[str, Any]) -> str:
    for section in ("donor", "comparison", "git_status"):
        if expected[section] != actual[section]:
            return f"{section} differs"
    expected_inventory = expected["inventory"]
    actual_inventory = actual["inventory"]
    for field in ("count", "bytes", "sha256"):
        if expected_inventory[field] != actual_inventory[field]:
            if field != "sha256":
                return f"inventory {field} differs"
    expected_rows = expected_inventory["rows"]
    actual_rows = actual_inventory["rows"]
    for index, (expected_row, actual_row) in enumerate(
        zip(expected_rows, actual_rows, strict=False)
    ):
        if expected_row != actual_row:
            return (
                f"inventory row {index} differs: expected "
                f"{expected_row['path']!r}, live {actual_row['path']!r}"
            )
    if len(expected_rows) != len(actual_rows):
        return "inventory row count differs"
    return "canonical payload differs"


def validate_live_match(manifest: dict[str, Any], donor_root: Path) -> None:
    """Re-read ``donor_root`` and require an exact match to ``manifest``."""

    actual = stable_live_manifest(donor_root)
    if manifest != actual:
        raise ProvenanceError(
            "live donor does not match the frozen manifest: "
            + _live_difference(manifest, actual)
        )


def write_manifest(path: Path, manifest: dict[str, Any]) -> None:
    """Atomically emit a generated manifest after full in-memory validation."""

    validate_manifest(manifest)
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists() and path.is_symlink():
        raise ProvenanceError("refusing to replace a symbolic manifest path")
    temporary_name: str | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="wb",
            dir=path.parent,
            prefix=f".{path.name}.",
            suffix=".tmp",
            delete=False,
        ) as temporary:
            temporary.write(canonical_manifest_bytes(manifest))
            temporary.flush()
            os.fsync(temporary.fileno())
            temporary_name = temporary.name
        os.replace(temporary_name, path)
        temporary_name = None
    finally:
        if temporary_name is not None:
            try:
                os.unlink(temporary_name)
            except FileNotFoundError:
                pass


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Validate the frozen build-efficiency donor source provenance."
    )
    parser.add_argument(
        "--manifest",
        type=Path,
        default=DEFAULT_MANIFEST,
        help="Manifest to validate or write (default: repository ci manifest).",
    )
    parser.add_argument(
        "--donor-root",
        type=Path,
        help="Optionally require an exact match from this live donor worktree.",
    )
    parser.add_argument(
        "--write-manifest",
        action="store_true",
        help="Explicitly regenerate --manifest from --donor-root.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    manifest_path = args.manifest.resolve(strict=False)
    if args.write_manifest:
        if args.donor_root is None:
            raise ProvenanceError("--write-manifest requires --donor-root")
        manifest = stable_live_manifest(args.donor_root)
        write_manifest(manifest_path, manifest)
        print(
            "wrote build-efficiency donor provenance: "
            f"{manifest_path} ({manifest['inventory']['count']} paths, "
            f"{manifest['inventory']['bytes']} bytes)"
        )
        return 0

    manifest = load_manifest(manifest_path)
    if manifest_path == DEFAULT_MANIFEST.resolve(strict=False):
        validate_live_extracted_assets(manifest, REPOSITORY_ROOT)
    if args.donor_root is not None:
        validate_live_match(manifest, args.donor_root)
        suffix = " and live donor match"
    else:
        suffix = ""
    print(
        "build-efficiency donor provenance is valid"
        f"{suffix}: {manifest['inventory']['count']} paths, "
        f"{manifest['inventory']['bytes']} bytes, "
        f"aggregate {manifest['inventory']['sha256']}"
    )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ProvenanceError) as error:
        print(f"build-efficiency donor provenance check failed: {error}", file=sys.stderr)
        raise SystemExit(1) from error
