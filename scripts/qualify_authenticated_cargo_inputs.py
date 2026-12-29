#!/usr/bin/env python3
"""Build and qualify the reviewed external Cargo inputs artifact.

This execution-free operator tool has an explicit two-pass artifact workflow.
``manifest`` first derives the reviewed Cargo-manifest identity from a clean,
exact Git commit.  ``bundle`` packages one canonical Cargo v4 lock and normalized
offline Cargo cache into the exact inner Actions-artifact member.  After upload
assigns an immutable numeric artifact ID, ``qualify`` reauthenticates that
existing bundle and publishes the checked qualification without replacing
either output.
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
from dataclasses import dataclass
from pathlib import Path
from typing import Any, BinaryIO, Sequence

import prepare_authenticated_cargo_inputs as prepare
import run_authenticated_cargo_windows as corridor


REVIEW_VALUE = re.compile(r"[!-~]{1,256}\Z")
MANIFEST_SHA256 = re.compile(r"[0-9a-f]{64}\Z")
FIXED_ZIP_TIME = (1980, 1, 1, 0, 0, 0)
READ_CHUNK_BYTES = 1024 * 1024


@dataclass(frozen=True)
class CacheEntry:
    """One normalized offline-cache directory or regular file."""

    path: Path
    relative: str
    is_directory: bool
    executable: bool


@dataclass(frozen=True)
class BundleFile:
    """Stable on-disk identity of one potentially multi-gigabyte bundle."""

    path: Path
    size: int
    sha256: str
    identity: tuple[int, ...]


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse the explicit reviewed inputs and exclusive outputs."""

    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)
    manifest = commands.add_parser(
        "manifest", help="derive the manifest identity of one clean exact commit"
    )
    manifest.add_argument("--root", type=Path, required=True)
    manifest.add_argument("--source-commit", required=True)
    bundle = commands.add_parser(
        "bundle", help="build the deterministic upload member"
    )
    bundle.add_argument("--cargo-lock", type=Path, required=True)
    bundle.add_argument("--cargo-home", type=Path, required=True)
    bundle.add_argument("--out", type=Path, required=True)
    qualify = commands.add_parser(
        "qualify", help="bind an uploaded bundle to its real artifact ID"
    )
    qualify.add_argument(
        "--repository",
        default=os.environ.get("GITHUB_REPOSITORY"),
        help="GitHub owner/repository containing the immutable Actions artifact.",
    )
    qualify.add_argument("--manifest-tree-sha256", required=True)
    qualify.add_argument("--artifact-id", required=True)
    qualify.add_argument("--reviewed-by", required=True)
    qualify.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    if args.operation == "manifest":
        if re.fullmatch(r"[0-9a-f]{40}", args.source_commit) is None:
            parser.error("--source-commit must be a lowercase 40-character commit")
    elif args.operation == "qualify":
        if (
            not isinstance(args.repository, str)
            or prepare.REPOSITORY.fullmatch(args.repository) is None
        ):
            parser.error("--repository must be an owner/repository name")
        if MANIFEST_SHA256.fullmatch(args.manifest_tree_sha256) is None:
            parser.error("--manifest-tree-sha256 must be a lowercase SHA-256")
        if re.fullmatch(r"[1-9][0-9]{0,19}", args.artifact_id) is None:
            parser.error("--artifact-id must be a positive decimal artifact ID")
        if REVIEW_VALUE.fullmatch(args.reviewed_by) is None:
            parser.error("--reviewed-by must be 1..256 printable non-space ASCII bytes")
    return args


def _canonical_source_root(path: Path) -> Path:
    """Return one canonical non-symlink repository directory."""

    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or absolute.is_symlink() or not absolute.is_dir():
        raise ValueError("--root must be a canonical non-symlink directory")
    if resolved == Path(resolved.anchor):
        raise ValueError("--root must not be a filesystem root")
    return resolved


def _profile_module() -> Any:
    """Load the Unix source verifier only for the manifest operation."""

    # Keep bundle/qualify portable: profile_cargo_build deliberately imports
    # Unix resource controls that are irrelevant to those two operations.
    import profile_cargo_build

    return profile_cargo_build


def _manifest_git_environment(root: Path, profile: Any) -> dict[str, str]:
    """Return the closed environment used only for read-only Git inventory."""

    environment = {
        key: os.environ[key]
        for key in ("PATH", "SYSTEMROOT")
        if key in os.environ and os.environ[key]
    }
    environment.setdefault("PATH", os.defpath)
    for entry in environment["PATH"].split(os.pathsep):
        if not entry or not Path(entry).is_absolute():
            raise ValueError("PATH entries must be absolute and non-empty")
        if profile.resolve_inside(Path(entry), root):
            raise ValueError("PATH must not select Git from the repository")
    environment.update(
        {
            "GIT_ATTR_NOSYSTEM": "1",
            "GIT_CONFIG_COUNT": "5",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_KEY_0": "core.fsmonitor",
            "GIT_CONFIG_KEY_1": "core.hooksPath",
            "GIT_CONFIG_KEY_2": "core.untrackedCache",
            "GIT_CONFIG_KEY_3": "core.excludesFile",
            "GIT_CONFIG_KEY_4": "core.pager",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_SYSTEM": os.devnull,
            "GIT_CONFIG_VALUE_0": "false",
            "GIT_CONFIG_VALUE_1": os.devnull,
            "GIT_CONFIG_VALUE_2": "false",
            "GIT_CONFIG_VALUE_3": os.devnull,
            "GIT_CONFIG_VALUE_4": "",
            "GIT_NO_LAZY_FETCH": "1",
            "GIT_OPTIONAL_LOCKS": "0",
            "GIT_PAGER": "",
            "GIT_TERMINAL_PROMPT": "0",
            "HOME": str(root.parent),
            "LANG": "C",
            "LC_ALL": "C",
        }
    )
    return environment


def manifest_document(root: Path, source_commit: str) -> dict[str, Any]:
    """Derive one race-checked Cargo manifest identity from an exact commit."""

    profile = _profile_module()
    root = _canonical_source_root(root)
    root_identity = profile._directory_identity(root)
    safe_cwd = root.parent
    environment = _manifest_git_environment(root, profile)
    git_tool = profile.resolve_tool(
        "git",
        root,
        environment["PATH"],
        environment,
    )
    git = git_tool["resolved_path"]
    profile.validate_git_worktree(root, environment, git, safe_cwd)
    paths = profile.require_clean_source_at_commit(
        root, environment, git, safe_cwd, source_commit
    )
    fingerprint = profile.cargo_manifest_tree_fingerprint(
        root,
        paths,
        expected_identity=root_identity,
    )

    # Re-establish the clean commit and repeat the narrow read before emitting
    # anything.  This closes mutation windows between Git's full-tree check and
    # the manifest read without ever asking Cargo to parse or execute a file.
    post_paths = profile.require_clean_source_at_commit(
        root, environment, git, safe_cwd, source_commit
    )
    post_fingerprint = profile.cargo_manifest_tree_fingerprint(
        root,
        post_paths,
        expected_identity=root_identity,
    )
    if paths != post_paths or fingerprint != post_fingerprint:
        raise ValueError("source or Cargo manifest tree changed while fingerprinted")
    if profile._directory_identity(root) != root_identity:
        raise ValueError("repository source root changed while fingerprinted")
    return {
        "manifest_tree": {
            "bytes": fingerprint.bytes,
            "deleted": fingerprint.deleted,
            "files": fingerprint.files,
            "sha256": fingerprint.sha256,
        },
        "source_commit": source_commit,
    }


def _canonical_output(path: Path, *, label: str, required_name: str | None = None) -> Path:
    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    if absolute != parent / absolute.name or absolute.name in ("", ".", ".."):
        raise ValueError(f"{label} must be normalized in an existing directory")
    if required_name is not None and absolute.name != required_name:
        raise ValueError(f"{label} must end in {required_name}")
    if os.path.lexists(absolute):
        raise FileExistsError(f"refusing to replace existing output: {absolute}")
    return absolute


def _cache_root(path: Path) -> Path:
    absolute = path.absolute()
    resolved = absolute.resolve(strict=True)
    if absolute != resolved or absolute.is_symlink() or not absolute.is_dir():
        raise ValueError("--cargo-home must be a canonical non-symlink directory")
    names = sorted(entry.name for entry in os.scandir(absolute))
    if names != ["git", "registry"]:
        raise ValueError("--cargo-home must contain exactly git/ and registry/")
    if any(
        not (resolved / name).is_dir() or (resolved / name).is_symlink()
        for name in ("git", "registry")
    ):
        raise ValueError("--cargo-home git/ and registry/ roots must be directories")
    return resolved


def _path_identity(path: Path) -> tuple[int, ...]:
    metadata = path.lstat()
    return tuple(
        int(getattr(metadata, field))
        for field in corridor.STABLE_STAT_FIELDS
    )


def cache_inventory(root: Path) -> tuple[list[CacheEntry], dict[str, tuple[int, ...]]]:
    """Return a stable, Windows-safe lexical pre-order cache inventory."""

    entries: list[CacheEntry] = []
    identities: dict[str, tuple[int, ...]] = {}
    path_keys: set[str] = set()

    def visit(path: Path, relative: str) -> None:
        parts = Path(relative).parts
        if parts[:2] in (("git", "checkouts"), ("registry", "src")):
            raise ValueError(
                "Cargo cache must contain immutable archives/indexes/Git DB only; "
                f"expanded source is forbidden: {relative}"
            )
        corridor.validate_git_path(relative)
        corridor.register_windows_path(relative, path_keys, label="Cargo cache")
        metadata = path.lstat()
        if path.is_symlink() or corridor._is_reparse_point(metadata):
            raise ValueError(f"Cargo cache contains a link or reparse point: {relative}")
        if stat.S_ISDIR(metadata.st_mode):
            entries.append(CacheEntry(path, relative, True, False))
            identities[relative] = _path_identity(path)
            for child in sorted(path.iterdir(), key=lambda value: value.name):
                visit(child, f"{relative}/{child.name}")
            if identities[relative] != _path_identity(path):
                raise ValueError(f"Cargo cache directory changed during inventory: {relative}")
            return
        if stat.S_ISREG(metadata.st_mode):
            if metadata.st_size > corridor.MAX_SOURCE_FILE_BYTES:
                raise ValueError(f"Cargo cache file exceeds its byte limit: {relative}")
            if metadata.st_mode & 0o111:
                raise ValueError(
                    f"Cargo cache file must not be executable: {relative}"
                )
            entries.append(CacheEntry(path, relative, False, False))
            identities[relative] = _path_identity(path)
            return
        raise ValueError(f"Cargo cache contains a special entry: {relative}")

    for name in ("git", "registry"):
        visit(root / name, name)
    if len(entries) > corridor.MAX_CACHE_RECORDS:
        raise ValueError("Cargo cache contains too many entries")
    return entries, identities


def _zip_info(
    name: str, *, directory: bool, executable: bool = False, size: int = 0
) -> zipfile.ZipInfo:
    """Return one byte-stable, platform-independent stored ZIP entry."""

    info = zipfile.ZipInfo(name + ("/" if directory else ""), FIXED_ZIP_TIME)
    info.compress_type = zipfile.ZIP_STORED
    info.create_system = 3
    info.external_attr = (
        (stat.S_IFDIR | 0o700) << 16 | 0x10
        if directory
        else (stat.S_IFREG | (0o700 if executable else 0o600)) << 16
    )
    info.file_size = size
    return info


def _stream_file(
    path: Path,
    destination: BinaryIO,
    *,
    expected_identity: tuple[int, ...],
    maximum: int,
) -> tuple[int, str]:
    """Copy and hash one stable regular file into an independent ZIP member."""

    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    try:
        before = os.fstat(descriptor)
        if (
            not stat.S_ISREG(before.st_mode)
            or tuple(int(getattr(before, field)) for field in corridor.STABLE_STAT_FIELDS)
            != expected_identity
        ):
            raise ValueError(f"input file changed before packaging: {path}")
        digest = hashlib.sha256()
        observed = 0
        while True:
            chunk = os.read(descriptor, min(READ_CHUNK_BYTES, maximum + 1 - observed))
            if not chunk:
                break
            observed += len(chunk)
            if observed > maximum:
                raise ValueError(f"input file exceeds its byte limit: {path}")
            digest.update(chunk)
            destination.write(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    after_identity = tuple(
        int(getattr(after, field)) for field in corridor.STABLE_STAT_FIELDS
    )
    if after_identity != expected_identity or _path_identity(path) != expected_identity:
        raise ValueError(f"input file changed while packaged: {path}")
    return observed, digest.hexdigest()


def _lock_input(path: Path) -> corridor.StableFile:
    """Stable-read and validate a canonical Cargo v4 lock input."""

    lock = corridor.read_stable_file(
        path,
        label="--cargo-lock",
        max_bytes=corridor.MAX_LOCK_BYTES,
        required_name="Cargo.lock",
    )
    try:
        text = lock.payload.decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        raise ValueError("--cargo-lock must be canonical UTF-8") from error
    header = text.split("[[package]]", 1)[0]
    if (
        "\0" in text
        or "\r" in text
        or not text.endswith("\n")
        or re.search(r"(?m)^version = 4$", header) is None
        or "[[package]]\n" not in text
    ):
        raise ValueError("--cargo-lock must be a canonical Cargo v4 lockfile")
    return lock


def build_bundle(path: Path, lock: corridor.StableFile, cache_root: Path) -> corridor.TreeFingerprint:
    """Write one deterministic inner bundle and return its cache identity."""

    entries, identities = cache_inventory(cache_root)
    descriptor = os.open(
        path,
        os.O_RDWR | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
        0o600,
    )
    digest = hashlib.sha256()
    totals = {"records": 0, "files": 0, "bytes": 0}
    try:
        with os.fdopen(descriptor, "w+b", closefd=True) as output:
            descriptor = -1
            with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_STORED, allowZip64=True) as archive:
                lock_info = _zip_info("Cargo.lock", directory=False, size=len(lock.payload))
                archive.writestr(lock_info, lock.payload)
                for entry in entries:
                    archive_name = f"cargo-home/{entry.relative}"
                    totals["records"] += 1
                    if entry.is_directory:
                        archive.writestr(_zip_info(archive_name, directory=True), b"")
                        record = {"kind": "directory", "path": entry.relative}
                    else:
                        size = entry.path.stat().st_size
                        info = _zip_info(
                            archive_name,
                            directory=False,
                            executable=entry.executable,
                            size=size,
                        )
                        with archive.open(info, "w", force_zip64=True) as member:
                            observed, file_sha256 = _stream_file(
                                entry.path,
                                member,
                                expected_identity=identities[entry.relative],
                                maximum=corridor.MAX_SOURCE_FILE_BYTES,
                            )
                        totals["files"] += 1
                        totals["bytes"] += observed
                        if totals["bytes"] > corridor.MAX_SOURCE_BYTES:
                            raise ValueError("Cargo cache exceeds its total byte limit")
                        record = {
                            "bytes": observed,
                            "executable": entry.executable,
                            "kind": "file",
                            "path": entry.relative,
                            "sha256": file_sha256,
                        }
                    digest.update(corridor.canonical_json_bytes(record))
                    digest.update(b"\n")
            output.flush()
            os.fsync(output.fileno())
    finally:
        if descriptor >= 0:
            os.close(descriptor)
    if totals["files"] == 0 or totals["bytes"] == 0:
        raise ValueError("Cargo cache must contain non-empty files")
    if cache_inventory(cache_root) != (entries, identities):
        raise ValueError("Cargo cache inventory changed while packaged")
    fingerprint = corridor.TreeFingerprint(
        digest.hexdigest(), totals["records"], totals["files"], totals["bytes"]
    )
    if corridor.cargo_cache_tree_fingerprint(cache_root) != fingerprint:
        raise ValueError("Cargo cache changed while its bundle was finalized")
    return fingerprint


def qualification_document(
    *,
    artifact_id: str,
    bundle: BundleFile,
    cache: corridor.TreeFingerprint,
    lock: corridor.StableFile,
    manifest_tree_sha256: str,
    reviewed_by: str,
) -> dict[str, Any]:
    """Return the schema-closed reviewed Cargo input qualification."""

    return {
        "cargo_cache": {
            "bundle": {"bytes": bundle.size, "sha256": bundle.sha256},
            "tree": {
                "bytes": cache.bytes,
                "files": cache.files,
                "records": cache.records,
                "sha256": cache.sha256,
            },
        },
        "cargo_lock": {"bytes": len(lock.payload), "sha256": lock.sha256},
        "manifest_tree_sha256": manifest_tree_sha256,
        "qualification": "qualified",
        "required_rust_release": corridor.REQUIRED_RUST_RELEASE,
        "review": {"artifact_id": artifact_id, "reviewed_by": reviewed_by},
        "schema_version": corridor.SCHEMA_VERSION,
    }


def _temporary(parent: Path, stem: str) -> Path:
    return parent / f".{stem}.qualify-{secrets.token_hex(16)}"


def _write_json_exclusive(path: Path, document: dict[str, Any]) -> None:
    payload = (json.dumps(document, indent=2, sort_keys=True) + "\n").encode("utf-8")
    descriptor = os.open(
        path,
        os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0),
        0o600,
    )
    try:
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise OSError("qualification write made no progress")
            view = view[written:]
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def _publish_one(temporary: Path, output: Path) -> None:
    """Publish one file without replacing an existing path."""

    identity = (temporary.stat().st_dev, temporary.stat().st_ino)
    published = False
    try:
        os.link(temporary, output, follow_symlinks=False)
        published = True
    except BaseException:
        if published:
            metadata = output.stat(follow_symlinks=False)
            if (metadata.st_dev, metadata.st_ino) == identity:
                output.unlink()
        raise
    finally:
        temporary.unlink(missing_ok=True)
    descriptor = os.open(output.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def inspect_bundle(
    path: Path, *, working_directory: Path, require_upload_name: bool = True
) -> tuple[BundleFile, corridor.StableFile, corridor.TreeFingerprint]:
    """Extract and authenticate one existing deterministic upload member."""

    if require_upload_name and path.name != prepare.BUNDLE_NAME:
        raise ValueError(f"--bundle must end in {prepare.BUNDLE_NAME}")
    opening = prepare._stable_archive_identity(path, corridor.MAX_CACHE_BUNDLE_BYTES)
    digest = hashlib.sha256()
    size = 0
    with path.open("rb") as source:
        while True:
            chunk = source.read(READ_CHUNK_BYTES)
            if not chunk:
                break
            size += len(chunk)
            if size > corridor.MAX_CACHE_BUNDLE_BYTES:
                raise ValueError("--bundle exceeds its byte limit")
            digest.update(chunk)
    if prepare._stable_archive_identity(path, corridor.MAX_CACHE_BUNDLE_BYTES) != opening:
        raise ValueError("--bundle changed while hashed")
    bundle = BundleFile(path, size, digest.hexdigest(), opening)
    staging = Path(
        tempfile.mkdtemp(
            prefix=".iroha-cargo-input-inspect-", dir=working_directory
        )
    ).resolve(strict=True)
    identity = (staging.stat().st_dev, staging.stat().st_ino)
    try:
        prepare.extract_bundle(path, staging)
        if {entry.name for entry in staging.iterdir()} != {"Cargo.lock", "cargo-home"}:
            raise ValueError("Cargo input bundle contains unexpected top-level entries")
        lock = _lock_input(staging / "Cargo.lock")
        cache_root = _cache_root(staging / "cargo-home")
        cache = corridor.cargo_cache_tree_fingerprint(cache_root)
        if inspect_bundle_identity(path) != bundle:
            raise ValueError("Cargo input bundle changed while inspected")
        return bundle, lock, cache
    finally:
        if staging.exists():
            observed = (staging.stat().st_dev, staging.stat().st_ino)
            if observed != identity:
                raise ValueError("bundle inspection directory changed identity")
            shutil.rmtree(staging)


def inspect_bundle_identity(path: Path) -> BundleFile:
    """Reauthenticate an existing bundle without allocating its payload."""

    opening = prepare._stable_archive_identity(path, corridor.MAX_CACHE_BUNDLE_BYTES)
    digest = hashlib.sha256()
    size = 0
    with path.open("rb") as source:
        while True:
            chunk = source.read(READ_CHUNK_BYTES)
            if not chunk:
                break
            size += len(chunk)
            if size > corridor.MAX_CACHE_BUNDLE_BYTES:
                raise ValueError("--bundle exceeds its byte limit")
            digest.update(chunk)
    if prepare._stable_archive_identity(path, corridor.MAX_CACHE_BUNDLE_BYTES) != opening:
        raise ValueError("--bundle changed while hashed")
    return BundleFile(path, size, digest.hexdigest(), opening)


def extract_actions_bundle(outer: Path, destination: Path) -> BundleFile:
    """Extract the sole canonical upload member without buffering its bytes."""

    maximum = corridor.MAX_CACHE_BUNDLE_BYTES + prepare.MAX_OUTER_OVERHEAD
    opening = prepare._stable_archive_identity(outer, maximum)
    try:
        with zipfile.ZipFile(outer) as archive:
            entries = archive.infolist()
            if len(entries) != 1 or entries[0].filename != prepare.BUNDLE_NAME:
                raise ValueError(
                    f"Actions artifact must contain exactly one {prepare.BUNDLE_NAME}"
                )
            entry = entries[0]
            if not prepare.regular_zip_entry(entry, allow_directory=False):
                raise ValueError("Actions artifact bundle entry is not a regular file")
            if entry.file_size <= 0 or entry.file_size > corridor.MAX_CACHE_BUNDLE_BYTES:
                raise ValueError("uploaded Cargo input bundle has an invalid byte length")
            flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
            flags |= getattr(os, "O_NOFOLLOW", 0)
            descriptor = os.open(destination, flags, 0o600)
            try:
                with archive.open(entry) as source, os.fdopen(
                    descriptor, "wb", closefd=True
                ) as output:
                    descriptor = -1
                    observed, digest = prepare.stream_bounded(
                        source, output, corridor.MAX_CACHE_BUNDLE_BYTES
                    )
                    output.flush()
                    os.fsync(output.fileno())
            finally:
                if descriptor >= 0:
                    os.close(descriptor)
    except BaseException:
        destination.unlink(missing_ok=True)
        raise
    if prepare._stable_archive_identity(outer, maximum) != opening:
        destination.unlink(missing_ok=True)
        raise ValueError("Actions artifact ZIP changed during extraction")
    identity = inspect_bundle_identity(destination)
    if identity.size != observed or identity.sha256 != digest:
        destination.unlink(missing_ok=True)
        raise ValueError("downloaded Cargo input bundle changed after extraction")
    return identity


def download_actions_bundle(
    repository: str,
    artifact_id: str,
    token: str,
    *,
    working_directory: Path,
) -> tuple[Path, Path, BundleFile]:
    """Download and authenticate the exact immutable Actions artifact member."""

    nonce = secrets.token_hex(16)
    outer = working_directory / f".{prepare.BUNDLE_NAME}.artifact-{nonce}.zip"
    bundle = working_directory / f".{prepare.BUNDLE_NAME}.download-{nonce}"
    maximum = corridor.MAX_CACHE_BUNDLE_BYTES + prepare.MAX_OUTER_OVERHEAD
    try:
        downloaded = prepare.download_artifact(
            repository,
            artifact_id,
            token,
            maximum,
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


def run(argv: Sequence[str] | None = None) -> int:
    """Execute one half of the explicit build/upload/qualify workflow."""

    args = parse_args(argv)
    if args.operation == "manifest":
        document = manifest_document(args.root, args.source_commit)
        sys.stdout.write(corridor.canonical_json_bytes(document).decode("utf-8") + "\n")
        return 0
    if args.operation == "bundle":
        output = _canonical_output(
            args.out, label="--out", required_name=prepare.BUNDLE_NAME
        )
        lock = _lock_input(args.cargo_lock)
        cache_root = _cache_root(args.cargo_home)
        temporary = _temporary(output.parent, output.name)
        try:
            expected_cache = build_bundle(temporary, lock, cache_root)
            _, observed_lock, observed_cache = inspect_bundle(
                temporary,
                working_directory=output.parent,
                require_upload_name=False,
            )
            if observed_lock.payload != lock.payload or observed_cache != expected_cache:
                raise ValueError("generated Cargo input bundle failed self-verification")
            _publish_one(temporary, output)
        finally:
            temporary.unlink(missing_ok=True)
        return 0

    assert args.operation == "qualify"
    output = _canonical_output(args.out, label="--out")
    token = os.environ.get("IROHA_CI_ARTIFACT_TOKEN")
    if not token or "\r" in token or "\n" in token:
        raise ValueError(
            "IROHA_CI_ARTIFACT_TOKEN is required only while authenticating the upload"
        )
    outer, downloaded_bundle, downloaded_identity = download_actions_bundle(
        args.repository,
        args.artifact_id,
        token,
        working_directory=output.parent,
    )
    temporary = _temporary(output.parent, output.name)
    try:
        bundle, lock, cache = inspect_bundle(
            downloaded_bundle,
            working_directory=output.parent,
            require_upload_name=False,
        )
        if bundle != downloaded_identity:
            raise ValueError("downloaded Cargo input bundle identity changed")
        document = qualification_document(
            artifact_id=args.artifact_id,
            bundle=bundle,
            cache=cache,
            lock=lock,
            manifest_tree_sha256=args.manifest_tree_sha256,
            reviewed_by=args.reviewed_by,
        )
        _write_json_exclusive(temporary, document)
        # Exercise the exact runtime loader before publication.
        record = corridor.load_qualification(temporary)
        if record.value.cargo_cache_bundle_sha256 != bundle.sha256:
            raise ValueError("generated qualification does not bind the bundle")
        if inspect_bundle_identity(downloaded_bundle) != bundle:
            raise ValueError("Cargo input bundle changed during qualification")
        _publish_one(temporary, output)
    finally:
        temporary.unlink(missing_ok=True)
        outer.unlink(missing_ok=True)
        downloaded_bundle.unlink(missing_ok=True)
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    try:
        return run(argv)
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        print(f"qualify_authenticated_cargo_inputs: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
