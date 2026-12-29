#!/usr/bin/env python3
"""Bundle and qualify four authenticated compile-unit baseline profiles.

This execution-free tool has two explicit passes. ``bundle`` authenticates the
four reports and their adjacent Cargo/stderr logs and emits the one canonical
upload member. After upload assigns an immutable numeric artifact ID,
``qualify`` reauthenticates that exact existing bundle and publishes a new
schema-v3 baseline without replacing either input or output.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import secrets
import shutil
import stat
import sys
import tempfile
import zipfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Sequence

import check_compile_unit_budget as budget
import prepare_authenticated_cargo_inputs as artifact_transport


REVIEW_VALUE = re.compile(r"[!-~]{1,256}\Z")
BUNDLE_NAME = "iroha-compile-unit-baseline-profiles-v1.zip"
BUNDLE_MANIFEST = "profile_bundle_manifest.v1.json"
BUNDLE_SCHEMA_VERSION = 1
FIXED_ZIP_TIME = (1980, 1, 1, 0, 0, 0)
MAX_BUNDLE_BYTES = 4 * 1024 * 1024 * 1024
MAX_MEMBER_BYTES = 2 * 1024 * 1024 * 1024
MAX_MANIFEST_BYTES = 1024 * 1024
MAX_OUTER_OVERHEAD = 64 * 1024 * 1024


@dataclass(frozen=True)
class BundleIdentity:
    """Stable byte identity of one canonical uploaded profile bundle."""

    bytes: int
    sha256: str
    identity: tuple[int, ...] = field(compare=False)


@dataclass(frozen=True)
class BundleInspection:
    """Authenticated extracted bundle retained until baseline derivation ends."""

    identity: BundleIdentity
    profile_paths: tuple[Path, ...]
    root: Path


@dataclass(frozen=True)
class SourceIdentity:
    """Stable disk-backed identity of one profile evidence member."""

    path: Path
    bytes: int
    sha256: str
    identity: tuple[int, ...] = field(compare=False)


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse the exact baseline-qualification inputs."""

    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)
    bundle = commands.add_parser("bundle", help="build the deterministic upload member")
    bundle.add_argument(
        "--profile-report",
        action="append",
        type=Path,
        default=[],
        help="Authenticated schema-v3 baseline profile; repeat exactly four times.",
    )
    bundle.add_argument("--out", type=Path, required=True)
    qualify = commands.add_parser(
        "qualify", help="bind an uploaded profile bundle to its real artifact ID"
    )
    qualify.add_argument(
        "--repository",
        default=os.environ.get("GITHUB_REPOSITORY"),
        help="GitHub owner/repository containing the immutable Actions artifact.",
    )
    qualify.add_argument(
        "--baseline-revision",
        required=True,
        help="Independently selected 40-character baseline Git revision.",
    )
    qualify.add_argument(
        "--artifact-id",
        required=True,
        help="Immutable reviewed profile-bundle artifact coordinate.",
    )
    qualify.add_argument(
        "--reviewed-by",
        required=True,
        help="Non-secret independent reviewer identity.",
    )
    qualify.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    if args.operation == "bundle":
        if len(args.profile_report) != len(budget.REQUIRED_LANES):
            parser.error("--profile-report is required exactly four times")
    else:
        if re.fullmatch(r"[0-9a-f]{40}", args.baseline_revision) is None:
            parser.error("--baseline-revision must be a lowercase 40-character commit")
        if re.fullmatch(r"[1-9][0-9]{0,19}", args.artifact_id) is None:
            parser.error("--artifact-id must be a positive decimal artifact ID")
        if (
            not isinstance(args.repository, str)
            or artifact_transport.REPOSITORY.fullmatch(args.repository) is None
        ):
            parser.error("--repository must be an owner/repository name")
        if REVIEW_VALUE.fullmatch(args.reviewed_by) is None:
            parser.error("--reviewed-by must be 1..256 printable non-space ASCII bytes")
    return args


def qualified_baseline(
    profile_paths: Sequence[Path],
    *,
    baseline_revision: str,
    artifact_id: str,
    profile_bundle: BundleIdentity,
    reviewed_by: str,
) -> dict[str, Any]:
    """Authenticate four reports and derive their exact baseline contract."""

    budget._require_qualification_artifact_id(artifact_id, "--artifact-id")
    budget._require_review_string(reviewed_by, "--reviewed-by")
    if len(profile_paths) != len(budget.REQUIRED_LANES):
        raise budget.CompileUnitContractError(
            "baseline qualification requires exactly four profile reports"
        )
    profiles: dict[str, dict[str, Any]] = {}
    for path in profile_paths:
        profile = budget.load_profile(path)
        lane = profile["lane"]
        if lane in profiles:
            raise budget.CompileUnitContractError(
                f"duplicate baseline profile for lane {lane}"
            )
        profiles[lane] = profile
    if set(profiles) != set(budget.REQUIRED_LANES):
        missing = sorted(set(budget.REQUIRED_LANES) - set(profiles))
        raise budget.CompileUnitContractError(
            f"baseline profiles omit required lanes: {', '.join(missing)}"
        )

    revision_payloads = {
        budget.canonical_json_bytes(profile["revision_identity"])
        for profile in profiles.values()
    }
    comparison_payloads = {
        budget.canonical_json_bytes(profile["comparison_identity"])
        for profile in profiles.values()
    }
    if len(revision_payloads) != 1:
        raise budget.CompileUnitContractError(
            "baseline profiles do not share one revision, manifest tree, and lock"
        )
    if len(comparison_payloads) != 1:
        raise budget.CompileUnitContractError(
            "baseline profiles do not share one host/toolchain/jobs/environment identity"
        )
    first = profiles[next(iter(budget.REQUIRED_LANES))]
    revision = first["revision_identity"]
    comparison = first["comparison_identity"]
    if revision["git_revision"] != baseline_revision:
        raise budget.CompileUnitContractError(
            "authenticated profiles do not match --baseline-revision"
        )

    lanes: dict[str, dict[str, Any]] = {}
    bundle_rows: list[dict[str, Any]] = []
    for lane in budget.REQUIRED_LANES:
        profile = profiles[lane]
        lane_record = {
            "cargo_message_log_bytes": profile["message_log_bytes"],
            "cargo_message_log_sha256": profile["message_log_sha256"],
            "compile_units": profile["compile_units"],
            "profile_report_sha256": profile["sha256"],
            "reason": None,
            "status": "qualified",
            "unit_inventory_sha256": profile["unit_inventory_sha256"],
        }
        lanes[lane] = lane_record
        bundle_rows.append({"lane": lane, **lane_record})

    return {
        "artifact_identity": budget.ARTIFACT_IDENTITY,
        "baseline_identity": {
            "cargo_lock_bytes": revision["cargo_lock_bytes"],
            "cargo_lock_sha256": revision["cargo_lock_sha256"],
            "cargo_cache_bundle_bytes": revision["cargo_cache_bundle_bytes"],
            "cargo_cache_bundle_sha256": revision["cargo_cache_bundle_sha256"],
            "cargo_cache_tree_bytes": revision["cargo_cache_tree_bytes"],
            "cargo_cache_tree_files": revision["cargo_cache_tree_files"],
            "cargo_cache_tree_records": revision["cargo_cache_tree_records"],
            "cargo_cache_tree_sha256": revision["cargo_cache_tree_sha256"],
            "comparison_identity": comparison,
            "git_revision": revision["git_revision"],
            "manifest_tree_sha256": revision["manifest_tree_sha256"],
            "qualification_artifact_id": revision["qualification_artifact_id"],
            "qualification_bytes": revision["qualification_bytes"],
            "qualification_reviewed_by": revision["qualification_reviewed_by"],
            "qualification_sha256": revision["qualification_sha256"],
            "reason": None,
            "source_sha256": revision["source_sha256"],
            "status": "qualified",
        },
        "lanes": lanes,
        "policy": {
            "max_compile_unit_growth": 0,
            "required_profile_mode": budget.REQUIRED_PROFILE_MODE,
        },
        "required_rust_release": budget.REQUIRED_RUST_RELEASE,
        "review": {
            "artifact_id": artifact_id,
            "lane_records_sha256": budget.sha256_bytes(
                budget.canonical_json_bytes(bundle_rows)
            ),
            "profile_bundle_bytes": profile_bundle.bytes,
            "profile_bundle_sha256": profile_bundle.sha256,
            "reviewed_by": reviewed_by,
        },
        "schema_version": budget.BASELINE_SCHEMA_VERSION,
    }


def _stable_payload(path: Path, *, label: str, maximum: int) -> bytes:
    """Read one bounded singly linked file and reject replacement during read."""

    before = path.lstat()
    if (
        not stat.S_ISREG(before.st_mode)
        or before.st_nlink != 1
        or before.st_size < 0
        or before.st_size > maximum
    ):
        raise ValueError(f"{label} must be a bounded singly linked regular file")
    payload = path.read_bytes()
    after = path.lstat()
    identity = lambda value: (
        value.st_dev,
        value.st_ino,
        value.st_mode,
        value.st_nlink,
        value.st_size,
        value.st_mtime_ns,
        value.st_ctime_ns,
    )
    if identity(before) != identity(after) or len(payload) != before.st_size:
        raise ValueError(f"{label} changed while read")
    return payload


def _bundle_identity(path: Path) -> BundleIdentity:
    """Hash one bounded stable bundle incrementally."""

    before = path.lstat()
    fields = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    identity = tuple(int(getattr(before, field)) for field in fields)
    if (
        not stat.S_ISREG(before.st_mode)
        or before.st_nlink != 1
        or before.st_size < 1
        or before.st_size > MAX_BUNDLE_BYTES
    ):
        raise ValueError("profile bundle must be a bounded singly linked file")
    digest = hashlib.sha256()
    observed = 0
    with path.open("rb") as source:
        while True:
            chunk = source.read(1024 * 1024)
            if not chunk:
                break
            observed += len(chunk)
            if observed > MAX_BUNDLE_BYTES:
                raise ValueError("profile bundle exceeds its byte limit")
            digest.update(chunk)
    after = path.lstat()
    if (
        tuple(int(getattr(after, field)) for field in fields) != identity
        or observed != before.st_size
    ):
        raise ValueError("profile bundle changed while hashed")
    return BundleIdentity(observed, digest.hexdigest(), identity)


def extract_actions_bundle(outer: Path, destination: Path) -> BundleIdentity:
    """Extract the sole canonical profile bundle from one stable Actions ZIP."""

    maximum = MAX_BUNDLE_BYTES + MAX_OUTER_OVERHEAD
    opening = artifact_transport._stable_archive_identity(outer, maximum)
    try:
        with zipfile.ZipFile(outer) as archive:
            entries = archive.infolist()
            if len(entries) != 1 or entries[0].filename != BUNDLE_NAME:
                raise ValueError(
                    f"Actions artifact must contain exactly one {BUNDLE_NAME}"
                )
            entry = entries[0]
            if (
                not artifact_transport.regular_zip_entry(
                    entry, allow_directory=False
                )
                or entry.file_size < 1
                or entry.file_size > MAX_BUNDLE_BYTES
            ):
                raise ValueError("Actions profile-bundle member is unsafe")
            flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
            flags |= getattr(os, "O_CLOEXEC", 0)
            flags |= getattr(os, "O_NOFOLLOW", 0)
            descriptor = os.open(destination, flags, 0o600)
            try:
                with archive.open(entry) as source, os.fdopen(
                    descriptor, "wb", closefd=True
                ) as output:
                    descriptor = -1
                    observed, digest = artifact_transport.stream_bounded(
                        source, output, MAX_BUNDLE_BYTES
                    )
                    output.flush()
                    os.fsync(output.fileno())
            finally:
                if descriptor >= 0:
                    os.close(descriptor)
    except BaseException:
        destination.unlink(missing_ok=True)
        raise
    if artifact_transport._stable_archive_identity(outer, maximum) != opening:
        destination.unlink(missing_ok=True)
        raise ValueError("Actions artifact ZIP changed during extraction")
    identity = _bundle_identity(destination)
    if identity.bytes != observed or identity.sha256 != digest:
        destination.unlink(missing_ok=True)
        raise ValueError("downloaded profile bundle changed after extraction")
    return identity


def download_actions_bundle(
    repository: str,
    artifact_id: str,
    token: str,
    *,
    working_directory: Path,
) -> tuple[Path, Path, BundleIdentity]:
    """Download and authenticate the exact immutable Actions artifact member."""

    nonce = secrets.token_hex(16)
    outer = working_directory / f".{BUNDLE_NAME}.artifact-{nonce}.zip"
    bundle = working_directory / f".{BUNDLE_NAME}.download-{nonce}"
    try:
        downloaded = artifact_transport.download_artifact(
            repository,
            artifact_id,
            token,
            MAX_BUNDLE_BYTES + MAX_OUTER_OVERHEAD,
            outer,
        )
        if downloaded != outer:
            raise ValueError("Actions artifact downloader returned an unexpected path")
        identity = extract_actions_bundle(outer, bundle)
        return outer, bundle, identity
    except BaseException:
        outer.unlink(missing_ok=True)
        bundle.unlink(missing_ok=True)
        raise


def _canonical_output(path: Path, *, required_name: str | None = None) -> Path:
    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    if absolute != parent / absolute.name or absolute.name in ("", ".", ".."):
        raise ValueError("--out must be normalized in an existing directory")
    if required_name is not None and absolute.name != required_name:
        raise ValueError(f"--out must end in {required_name}")
    if os.path.lexists(absolute):
        raise FileExistsError(f"refusing to replace existing output: {absolute}")
    return absolute


def _safe_leaf(value: Any, *, label: str) -> str:
    if (
        not isinstance(value, str)
        or re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,255}", value) is None
        or value in (".", "..")
    ):
        raise ValueError(f"{label} must be a portable filename")
    return value


def _zip_info(name: str, size: int) -> zipfile.ZipInfo:
    info = zipfile.ZipInfo(name, FIXED_ZIP_TIME)
    info.compress_type = zipfile.ZIP_STORED
    info.create_system = 3
    info.external_attr = (stat.S_IFREG | 0o600) << 16
    info.file_size = size
    return info


def _source_identity(path: Path, *, label: str) -> SourceIdentity:
    """Hash one bounded source incrementally and bind its inode throughout."""

    before = path.lstat()
    fields = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    identity = tuple(int(getattr(before, field)) for field in fields)
    if (
        not stat.S_ISREG(before.st_mode)
        or before.st_nlink != 1
        or before.st_size < 0
        or before.st_size > MAX_MEMBER_BYTES
    ):
        raise ValueError(f"{label} must be a bounded singly linked regular file")
    digest = hashlib.sha256()
    observed = 0
    with path.open("rb") as source:
        while True:
            chunk = source.read(1024 * 1024)
            if not chunk:
                break
            observed += len(chunk)
            if observed > MAX_MEMBER_BYTES:
                raise ValueError(f"{label} exceeds its byte limit")
            digest.update(chunk)
    after = path.lstat()
    if (
        tuple(int(getattr(after, field)) for field in fields) != identity
        or observed != before.st_size
    ):
        raise ValueError(f"{label} changed while hashed")
    return SourceIdentity(path, observed, digest.hexdigest(), identity)


def _profile_files(path: Path) -> tuple[str, list[tuple[str, SourceIdentity]]]:
    """Authenticate one profile and bind its adjacent evidence files on disk."""

    authenticated = budget.load_profile(path)
    lane = authenticated["lane"]
    report = _stable_payload(path, label=f"profile report {path}", maximum=MAX_MEMBER_BYTES)
    try:
        document = json.loads(report)
        result = document["result"]
    except (json.JSONDecodeError, KeyError, TypeError) as error:
        raise ValueError(f"profile report {path} has invalid result metadata") from error
    report_name = _safe_leaf(path.name, label="profile report name")
    message_name = _safe_leaf(result.get("message_log"), label="message log name")
    stderr_name = _safe_leaf(result.get("stderr_log"), label="stderr log name")
    if len({report_name, message_name, stderr_name}) != 3:
        raise ValueError(f"profile report {path} aliases an adjacent evidence file")
    members = [
        (
            report_name,
            _source_identity(path, label=f"profile report {path}"),
        )
    ]
    for name, kind in ((message_name, "message log"), (stderr_name, "stderr log")):
        members.append(
            (
                name,
                _source_identity(
                    path.parent / name,
                    label=f"{kind} for {path}",
                ),
            )
        )
    return lane, members


def _bundle_rows(
    profile_paths: Sequence[Path],
) -> tuple[list[dict[str, Any]], dict[str, SourceIdentity]]:
    rows_by_lane: dict[str, dict[str, Any]] = {}
    sources: dict[str, SourceIdentity] = {}
    for path in profile_paths:
        lane, files = _profile_files(path)
        if lane in rows_by_lane:
            raise ValueError(f"duplicate profile bundle lane: {lane}")
        records = []
        for leaf, source in files:
            member = f"lanes/{lane}/{leaf}"
            if member in sources:
                raise ValueError(f"duplicate profile bundle member: {member}")
            sources[member] = source
            records.append(
                {
                    "bytes": source.bytes,
                    "path": member,
                    "sha256": source.sha256,
                }
            )
        rows_by_lane[lane] = {
            "files": records,
            "lane": lane,
            "profile": records[0]["path"],
        }
    if set(rows_by_lane) != set(budget.REQUIRED_LANES):
        raise ValueError("profile bundle must contain every required lane exactly once")
    return [rows_by_lane[lane] for lane in budget.REQUIRED_LANES], sources


def _stream_source_to_archive(
    archive: zipfile.ZipFile, member: str, source: SourceIdentity
) -> None:
    """Copy one authenticated source into a stored member without buffering it."""

    digest = hashlib.sha256()
    observed = 0
    with source.path.open("rb") as input_file, archive.open(
        _zip_info(member, source.bytes), "w", force_zip64=True
    ) as output:
        while True:
            chunk = input_file.read(1024 * 1024)
            if not chunk:
                break
            observed += len(chunk)
            if observed > source.bytes:
                raise ValueError(f"profile evidence source grew while archiving: {member}")
            digest.update(chunk)
            output.write(chunk)
    current = _source_identity(source.path, label=f"profile evidence {member}")
    if (
        observed != source.bytes
        or digest.hexdigest() != source.sha256
        or current != source
        or current.identity != source.identity
    ):
        raise ValueError(f"profile evidence source changed while archiving: {member}")


def build_bundle(path: Path, profile_paths: Sequence[Path]) -> BundleIdentity:
    """Write the canonical deterministic four-profile upload member."""

    rows, sources = _bundle_rows(profile_paths)
    manifest = budget.canonical_json_bytes(
        {
            "artifact_identity": budget.ARTIFACT_IDENTITY,
            "lanes": rows,
            "schema_version": BUNDLE_SCHEMA_VERSION,
        }
    ) + b"\n"
    if len(manifest) > MAX_MANIFEST_BYTES:
        raise ValueError("profile bundle manifest exceeds its byte limit")
    # Stored ZIP members carry one local and one central-directory header.
    # Reject the complete deterministic upper bound before creating the output,
    # rather than writing a multi-gigabyte archive only to reject it afterward.
    members = [(BUNDLE_MANIFEST, len(manifest)), *[
        (member, source.bytes) for member, source in sources.items()
    ]]
    # force_zip64=True adds local and sometimes central ZIP64 fields. Reserve a
    # deliberately generous one-megabyte envelope for every local/central
    # header, ZIP64 EOCD/locator, and alignment detail. With only 13 closed
    # members this is an actual upper bound, not a post-write estimate.
    stored_upper_bound = 1024 * 1024 + sum(
        size + 2 * len(name.encode("utf-8")) for name, size in members
    )
    if stored_upper_bound > MAX_BUNDLE_BYTES:
        raise ValueError("profile bundle members exceed the aggregate byte limit")
    with path.open("xb") as output:
        os.chmod(path, 0o600)
        with zipfile.ZipFile(
            output, "w", compression=zipfile.ZIP_STORED, allowZip64=True
        ) as archive:
            archive.writestr(_zip_info(BUNDLE_MANIFEST, len(manifest)), manifest)
            for row in rows:
                for record in row["files"]:
                    member = record["path"]
                    _stream_source_to_archive(archive, member, sources[member])
        output.flush()
        os.fsync(output.fileno())
    return _bundle_identity(path)


def inspect_bundle(path: Path, *, working_directory: Path) -> BundleInspection:
    """Extract and reauthenticate one existing canonical profile bundle."""

    identity = _bundle_identity(path)
    root = Path(tempfile.mkdtemp(prefix=".compile-unit-bundle-", dir=working_directory))
    try:
        with zipfile.ZipFile(path) as archive:
            infos = archive.infolist()
            if not infos or infos[0].filename != BUNDLE_MANIFEST:
                raise ValueError("profile bundle must begin with its canonical manifest")
            names = [info.filename for info in infos]
            if len(names) != len(set(names)):
                raise ValueError("profile bundle contains duplicate members")
            info_by_name = {info.filename: info for info in infos}
            total = 0
            for info in infos:
                if (
                    info.is_dir()
                    or info.compress_type != zipfile.ZIP_STORED
                    or stat.S_IFMT(info.external_attr >> 16) != stat.S_IFREG
                    or info.file_size > MAX_MEMBER_BYTES
                ):
                    raise ValueError(f"profile bundle member is unsafe: {info.filename}")
                total += info.file_size
                if total > MAX_BUNDLE_BYTES:
                    raise ValueError("profile bundle members exceed the aggregate byte limit")
            manifest_info = info_by_name[BUNDLE_MANIFEST]
            if manifest_info.file_size > MAX_MANIFEST_BYTES:
                raise ValueError("profile bundle manifest exceeds its byte limit")
            with archive.open(manifest_info) as manifest_source:
                manifest_payload = artifact_transport.read_bounded(
                    manifest_source, MAX_MANIFEST_BYTES
                )
            try:
                manifest = json.loads(manifest_payload)
            except json.JSONDecodeError as error:
                raise ValueError("profile bundle manifest is invalid JSON") from error
            if set(manifest) != {"artifact_identity", "lanes", "schema_version"}:
                raise ValueError("profile bundle manifest has ambiguous fields")
            if (
                manifest["schema_version"] != BUNDLE_SCHEMA_VERSION
                or manifest["artifact_identity"] != budget.ARTIFACT_IDENTITY
                or not isinstance(manifest["lanes"], list)
            ):
                raise ValueError("profile bundle manifest has the wrong contract")
            expected_names = [BUNDLE_MANIFEST]
            profile_paths: list[Path] = []
            seen_lanes: list[str] = []
            for row in manifest["lanes"]:
                if not isinstance(row, dict) or set(row) != {"files", "lane", "profile"}:
                    raise ValueError("profile bundle lane has ambiguous fields")
                lane = row["lane"]
                if lane not in budget.REQUIRED_LANES or lane in seen_lanes:
                    raise ValueError("profile bundle has an invalid or duplicate lane")
                seen_lanes.append(lane)
                if not isinstance(row["files"], list) or len(row["files"]) != 3:
                    raise ValueError("profile bundle lane must contain three evidence files")
                lane_paths = []
                for record in row["files"]:
                    if not isinstance(record, dict) or set(record) != {"bytes", "path", "sha256"}:
                        raise ValueError("profile bundle file has ambiguous fields")
                    member = record["path"]
                    record_bytes = record["bytes"]
                    record_sha256 = record["sha256"]
                    if (
                        not isinstance(member, str)
                        or not member.startswith(f"lanes/{lane}/")
                        or Path(member).as_posix() != member
                        or ".." in Path(member).parts
                        or type(record_bytes) is not int
                        or record_bytes < 0
                        or record_bytes > MAX_MEMBER_BYTES
                        or not isinstance(record_sha256, str)
                        or re.fullmatch(r"[0-9a-f]{64}", record_sha256) is None
                    ):
                        raise ValueError("profile bundle file record is unsafe")
                    info = info_by_name.get(member)
                    if info is None or info.file_size != record_bytes:
                        raise ValueError(
                            f"profile bundle member length differs: {member}"
                        )
                    destination = root / member
                    destination.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
                    flags |= getattr(os, "O_CLOEXEC", 0)
                    flags |= getattr(os, "O_NOFOLLOW", 0)
                    descriptor = os.open(destination, flags, 0o600)
                    digest = hashlib.sha256()
                    observed = 0
                    try:
                        with archive.open(info) as source, os.fdopen(
                            descriptor, "wb", closefd=True
                        ) as output:
                            descriptor = -1
                            while True:
                                chunk = source.read(1024 * 1024)
                                if not chunk:
                                    break
                                observed += len(chunk)
                                if observed > record_bytes:
                                    raise ValueError(
                                        f"profile bundle member grew: {member}"
                                    )
                                digest.update(chunk)
                                output.write(chunk)
                            output.flush()
                            os.fsync(output.fileno())
                    finally:
                        if descriptor >= 0:
                            os.close(descriptor)
                    if observed != record_bytes or digest.hexdigest() != record_sha256:
                        destination.unlink(missing_ok=True)
                        raise ValueError(
                            f"profile bundle member authentication failed: {member}"
                        )
                    os.chmod(destination, 0o600)
                    expected_names.append(member)
                    lane_paths.append(member)
                if row["profile"] not in lane_paths:
                    raise ValueError("profile bundle lane does not identify its report")
                profile_paths.append(root / row["profile"])
            if seen_lanes != list(budget.REQUIRED_LANES) or names != expected_names:
                raise ValueError("profile bundle member order/inventory is not canonical")
        for profile_path in profile_paths:
            budget.load_profile(profile_path)
        if _bundle_identity(path) != identity:
            raise ValueError("profile bundle changed while inspected")
        return BundleInspection(identity, tuple(profile_paths), root)
    except BaseException:
        shutil.rmtree(root, ignore_errors=True)
        raise


def publish_exclusive(
    path: Path,
    document: dict[str, Any],
    *,
    validator: Any | None = None,
) -> None:
    """Atomically publish a new baseline without replacing any path."""

    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    if absolute != parent / absolute.name or absolute.name in ("", ".", ".."):
        raise ValueError("--out must be a normalized path in an existing directory")
    if os.path.lexists(absolute):
        raise FileExistsError(f"refusing to replace existing baseline: {absolute}")
    payload = (json.dumps(document, indent=2, sort_keys=True) + "\n").encode("utf-8")
    temporary = parent / f".{absolute.name}.qualify-{secrets.token_hex(16)}"
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    flags |= getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(temporary, flags, 0o600)
    published = False
    published_identity: tuple[int, int] | None = None
    try:
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise OSError("baseline write did not make progress")
            view = view[written:]
        os.fsync(descriptor)
        os.close(descriptor)
        descriptor = -1
        if validator is not None:
            validator(temporary)
        os.link(temporary, absolute, follow_symlinks=False)
        published = True
        linked = absolute.lstat()
        published_identity = (linked.st_dev, linked.st_ino)
        temporary.unlink()
        directory = os.open(parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
        if absolute.stat().st_nlink != 1 or absolute.read_bytes() != payload:
            raise OSError("published baseline identity or bytes are invalid")
    finally:
        if descriptor >= 0:
            os.close(descriptor)
        if temporary.exists():
            temporary.unlink()
        if published and sys.exc_info()[0] is not None and published_identity is not None:
            try:
                observed = absolute.lstat()
                if (observed.st_dev, observed.st_ino) == published_identity:
                    absolute.unlink()
            except FileNotFoundError:
                pass


def publish_file_exclusive(temporary: Path, output: Path, identity: BundleIdentity) -> None:
    """Publish a byte-authenticated temporary file without replacement."""

    if _bundle_identity(temporary) != identity:
        raise ValueError("temporary profile bundle changed before publication")
    os.link(temporary, output, follow_symlinks=False)
    try:
        temporary.unlink()
        if _bundle_identity(output).sha256 != identity.sha256 or _bundle_identity(output).bytes != identity.bytes:
            raise ValueError("published profile bundle identity is invalid")
        directory = os.open(output.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    except BaseException:
        output.unlink(missing_ok=True)
        raise


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        if args.operation == "bundle":
            output = _canonical_output(args.out, required_name=BUNDLE_NAME)
            temporary = output.parent / f".{output.name}.build-{secrets.token_hex(16)}"
            try:
                identity = build_bundle(temporary, args.profile_report)
                inspection = inspect_bundle(temporary, working_directory=output.parent)
                try:
                    if inspection.identity != identity:
                        raise ValueError("generated profile bundle failed self-verification")
                finally:
                    shutil.rmtree(inspection.root)
                publish_file_exclusive(temporary, output, identity)
            finally:
                temporary.unlink(missing_ok=True)
            return 0

        # Qualification authenticates the immutable Actions coordinate itself;
        # a local file plus an unrelated numeric ID is not provenance.
        token = os.environ.get("IROHA_CI_ARTIFACT_TOKEN")
        if not token:
            raise ValueError("IROHA_CI_ARTIFACT_TOKEN is required")
        output = _canonical_output(args.out)
        outer, downloaded_bundle, downloaded_identity = download_actions_bundle(
            args.repository,
            args.artifact_id,
            token,
            working_directory=output.parent,
        )
        inspection: BundleInspection | None = None
        try:
            inspection = inspect_bundle(
                downloaded_bundle, working_directory=output.parent
            )
            if inspection.identity != downloaded_identity:
                raise ValueError("downloaded Actions bundle identity changed")
            document = qualified_baseline(
                inspection.profile_paths,
                baseline_revision=args.baseline_revision,
                artifact_id=args.artifact_id,
                profile_bundle=inspection.identity,
                reviewed_by=args.reviewed_by,
            )
            if _bundle_identity(downloaded_bundle) != inspection.identity:
                raise ValueError("profile bundle changed during qualification")
            publish_exclusive(output, document, validator=budget.load_baseline)
            budget.load_baseline(output)
        finally:
            if inspection is not None:
                shutil.rmtree(inspection.root)
            downloaded_bundle.unlink(missing_ok=True)
            outer.unlink(missing_ok=True)
    except (OSError, ValueError, zipfile.BadZipFile, budget.CompileUnitContractError) as error:
        print(f"qualify_compile_unit_baseline: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
