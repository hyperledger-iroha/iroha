#!/usr/bin/env python3
"""Fetch and materialize the reviewed external lock and offline Cargo cache."""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import stat
import sys
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath
from typing import BinaryIO, Sequence

import run_authenticated_cargo_windows as corridor


BUNDLE_NAME = "iroha-authenticated-cargo-inputs-v1.zip"
MAX_OUTER_OVERHEAD = 64 * 1024 * 1024
# The reviewed tree count covers cargo-home only; the inner bundle also has
# exactly one Cargo.lock member.
MAX_ENTRIES = corridor.MAX_CACHE_RECORDS + 1
MAX_FILE_BYTES = 4 * 1024 * 1024 * 1024
MAX_TREE_BYTES = 64 * 1024 * 1024 * 1024
REPOSITORY = re.compile(r"[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}\Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Expose the authenticated API redirect without forwarding credentials."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: ANN001
        return None


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--qualification",
        type=Path,
        default=Path("ci/authenticated_cargo_lock.json"),
    )
    parser.add_argument("--output-root", type=Path, required=True)
    parser.add_argument(
        "--repository",
        default=os.environ.get("GITHUB_REPOSITORY"),
        help="GitHub owner/repository containing the immutable artifact.",
    )
    parser.add_argument(
        "--artifact-zip",
        type=Path,
        help="Pre-downloaded GitHub artifact ZIP (otherwise use the Actions API).",
    )
    args = parser.parse_args(argv)
    if args.artifact_zip is None and (
        not isinstance(args.repository, str)
        or REPOSITORY.fullmatch(args.repository) is None
    ):
        parser.error("--repository must be an owner/repository name")
    return args


def read_bounded(stream: BinaryIO, maximum: int) -> bytes:
    """Read at most ``maximum`` bytes and reject an oversized response."""

    chunks: list[bytes] = []
    observed = 0
    while True:
        chunk = stream.read(min(1024 * 1024, maximum + 1 - observed))
        if not chunk:
            break
        observed += len(chunk)
        if observed > maximum:
            raise ValueError("authenticated Cargo artifact exceeds its byte limit")
        chunks.append(chunk)
    return b"".join(chunks)


def stream_bounded(stream: BinaryIO, destination: BinaryIO, maximum: int) -> tuple[int, str]:
    """Copy one bounded stream while returning its exact size and SHA-256."""

    digest = hashlib.sha256()
    observed = 0
    while True:
        chunk = stream.read(min(1024 * 1024, maximum + 1 - observed))
        if not chunk:
            break
        observed += len(chunk)
        if observed > maximum:
            raise ValueError("authenticated Cargo artifact exceeds its byte limit")
        digest.update(chunk)
        destination.write(chunk)
    return observed, digest.hexdigest()


def download_artifact(
    repository: str,
    artifact_id: str,
    token: str,
    maximum: int,
    destination: Path | None = None,
) -> bytes | Path:
    """Download one immutable Actions artifact without buffering it in runtime use."""

    owner, name = repository.split("/", 1)
    api = (
        "https://api.github.com/repos/"
        f"{urllib.parse.quote(owner, safe='')}/{urllib.parse.quote(name, safe='')}"
        f"/actions/artifacts/{artifact_id}/zip"
    )
    request = urllib.request.Request(
        api,
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {token}",
            "User-Agent": "iroha-authenticated-cargo-inputs-v1",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    opener = urllib.request.build_opener(NoRedirect())
    try:
        opener.open(request, timeout=30)
    except urllib.error.HTTPError as error:
        if error.code != 302:
            raise ValueError(
                f"GitHub artifact request failed with HTTP {error.code}"
            ) from error
        location = error.headers.get("Location")
    else:
        raise ValueError("GitHub artifact endpoint did not return its signed redirect")
    if not location:
        raise ValueError("GitHub artifact response omitted its signed redirect")
    parsed = urllib.parse.urlsplit(location)
    if (
        parsed.scheme != "https"
        or not parsed.hostname
        or parsed.username is not None
        or parsed.password is not None
        or parsed.fragment
        or parsed.port not in (None, 443)
    ):
        raise ValueError("GitHub artifact redirect is not a canonical HTTPS URL")
    unsigned = urllib.request.Request(
        location,
        headers={"User-Agent": "iroha-authenticated-cargo-inputs-v1"},
    )
    with urllib.request.urlopen(unsigned, timeout=120) as response:
        if destination is None:
            # Compatibility helper for focused unit tests. The CI path always
            # provides an exclusive destination and never buffers the archive.
            return read_bounded(response, maximum)
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
        flags |= getattr(os, "O_NOFOLLOW", 0)
        descriptor = os.open(destination, flags, 0o600)
        try:
            with os.fdopen(descriptor, "wb", closefd=True) as output:
                descriptor = -1
                stream_bounded(response, output, maximum)
                output.flush()
                os.fsync(output.fileno())
        finally:
            if descriptor >= 0:
                os.close(descriptor)
        return destination


def _zip_source(value: bytes | Path) -> io.BytesIO | Path:
    return io.BytesIO(value) if isinstance(value, bytes) else value


def _stable_archive_identity(path: Path, maximum: int) -> tuple[int, ...]:
    metadata = path.lstat()
    if (
        not stat.S_ISREG(metadata.st_mode)
        or metadata.st_nlink != 1
        or metadata.st_size < 0
        or metadata.st_size > maximum
    ):
        raise ValueError("artifact ZIP must be a bounded singly linked regular file")
    return tuple(
        int(getattr(metadata, name))
        for name in (
            "st_dev",
            "st_ino",
            "st_mode",
            "st_nlink",
            "st_size",
            "st_mtime_ns",
            "st_ctime_ns",
        )
    )


def regular_zip_entry(info: zipfile.ZipInfo, *, allow_directory: bool) -> bool:
    """Return whether one ZIP entry is an ordinary file/directory."""

    if info.flag_bits & 0x1:
        return False
    mode = (info.external_attr >> 16) & 0xFFFF
    kind = stat.S_IFMT(mode)
    if info.is_dir():
        return allow_directory and kind in (0, stat.S_IFDIR)
    return kind in (0, stat.S_IFREG)


def inner_bundle(
    outer: bytes | Path,
    qualification: corridor.Qualification,
    destination: Path | None = None,
) -> bytes | Path:
    """Stream-authenticate the sole normalized inner bundle."""

    maximum = qualification.cargo_cache_bundle_bytes + MAX_OUTER_OVERHEAD
    opening = _stable_archive_identity(outer, maximum) if isinstance(outer, Path) else None
    try:
        with zipfile.ZipFile(_zip_source(outer)) as archive:
            entries = [entry for entry in archive.infolist() if not entry.is_dir()]
            if len(entries) != 1 or entries[0].filename != BUNDLE_NAME:
                raise ValueError(
                    f"Actions artifact must contain exactly one {BUNDLE_NAME}"
                )
            entry = entries[0]
            if not regular_zip_entry(entry, allow_directory=False):
                raise ValueError("Actions artifact bundle entry is not a regular file")
            if entry.file_size != qualification.cargo_cache_bundle_bytes:
                raise ValueError("Cargo input bundle byte length differs from qualification")
            with archive.open(entry) as source:
                if destination is None:
                    payload = read_bounded(source, qualification.cargo_cache_bundle_bytes)
                    observed = len(payload)
                    digest = hashlib.sha256(payload).hexdigest()
                else:
                    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
                    flags |= getattr(os, "O_NOFOLLOW", 0)
                    descriptor = os.open(destination, flags, 0o600)
                    try:
                        with os.fdopen(descriptor, "wb", closefd=True) as output:
                            descriptor = -1
                            observed, digest = stream_bounded(
                                source, output, qualification.cargo_cache_bundle_bytes
                            )
                            output.flush()
                            os.fsync(output.fileno())
                    finally:
                        if descriptor >= 0:
                            os.close(descriptor)
    except (OSError, zipfile.BadZipFile, RuntimeError) as error:
        raise ValueError(f"invalid Actions artifact ZIP: {error}") from error
    if observed != qualification.cargo_cache_bundle_bytes:
        raise ValueError("Cargo input bundle changed while extracted")
    if digest != qualification.cargo_cache_bundle_sha256:
        raise ValueError("Cargo input bundle SHA-256 differs from qualification")
    if isinstance(outer, Path) and _stable_archive_identity(outer, maximum) != opening:
        raise ValueError("Actions artifact ZIP changed during extraction")
    return payload if destination is None else destination


def safe_member(info: zipfile.ZipInfo) -> PurePosixPath:
    """Validate one portable inner-bundle member path and type."""

    name = info.filename
    if "\\" in name or "\0" in name:
        raise ValueError("Cargo input bundle contains a non-portable path")
    candidate = PurePosixPath(name.rstrip("/"))
    if (
        not candidate.parts
        or candidate.is_absolute()
        or any(part in ("", ".", "..") for part in candidate.parts)
    ):
        raise ValueError("Cargo input bundle contains an unsafe path")
    if not regular_zip_entry(info, allow_directory=True):
        raise ValueError("Cargo input bundle contains a link or special entry")
    if candidate.parts[:3] in (
        ("cargo-home", "git", "checkouts"),
        ("cargo-home", "registry", "src"),
    ):
        raise ValueError("Cargo input bundle expanded source is forbidden")
    archived_mode = (info.external_attr >> 16) & 0o777
    if not info.is_dir() and archived_mode & 0o111:
        raise ValueError("Cargo input bundle contains an executable file")
    return candidate


def extract_bundle(bundle: bytes | Path, staging: Path) -> None:
    """Extract a bounded normalized bundle into one new owned directory."""

    try:
        archive = zipfile.ZipFile(_zip_source(bundle))
    except zipfile.BadZipFile as error:
        raise ValueError(f"invalid Cargo input bundle ZIP: {error}") from error
    with archive:
        entries = archive.infolist()
        if not entries or len(entries) > MAX_ENTRIES:
            raise ValueError("Cargo input bundle has an invalid entry count")
        paths: set[str] = set()
        windows_keys: set[str] = set()
        total = 0
        validated: list[tuple[zipfile.ZipInfo, PurePosixPath]] = []
        for info in entries:
            relative = safe_member(info)
            normalized = relative.as_posix()
            if normalized in paths:
                raise ValueError("Cargo input bundle contains duplicate paths")
            paths.add(normalized)
            corridor.register_windows_path(
                normalized, windows_keys, label="Cargo input bundle"
            )
            if not info.is_dir():
                if info.file_size > MAX_FILE_BYTES:
                    raise ValueError("Cargo input bundle contains an oversized file")
                if normalized == "Cargo.lock":
                    if info.file_size > corridor.MAX_LOCK_BYTES:
                        raise ValueError("Cargo input bundle lock exceeds its byte limit")
                else:
                    total += info.file_size
                    if total > MAX_TREE_BYTES:
                        raise ValueError("Cargo input bundle exceeds its cache-tree byte limit")
            validated.append((info, relative))
        required = {"Cargo.lock", "cargo-home/git", "cargo-home/registry"}
        available = paths | {
            "/".join(PurePosixPath(path).parts[:depth])
            for path in paths
            for depth in range(1, len(PurePosixPath(path).parts) + 1)
        }
        if not required <= available:
            raise ValueError("Cargo input bundle omits its lock or cache roots")
        for info, relative in sorted(validated, key=lambda row: row[1].as_posix()):
            destination = staging.joinpath(*relative.parts)
            if info.is_dir():
                destination.mkdir(mode=0o700, parents=True, exist_ok=True)
                continue
            destination.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
            flags |= getattr(os, "O_NOFOLLOW", 0)
            archived_mode = (info.external_attr >> 16) & 0o777
            executable = bool(archived_mode & 0o111)
            descriptor = os.open(destination, flags, 0o700 if executable else 0o600)
            try:
                with archive.open(info) as source:
                    observed = 0
                    while True:
                        chunk = source.read(1024 * 1024)
                        if not chunk:
                            break
                        observed += len(chunk)
                        if observed > info.file_size:
                            raise ValueError("Cargo input bundle member expanded unexpectedly")
                        view = memoryview(chunk)
                        while view:
                            written = os.write(descriptor, view)
                            if written <= 0:
                                raise OSError("Cargo input extraction made no progress")
                            view = view[written:]
                    if observed != info.file_size:
                        raise ValueError("Cargo input bundle member length is invalid")
                os.fsync(descriptor)
            finally:
                os.close(descriptor)


def verify_materialized(root: Path, qualification: corridor.Qualification) -> None:
    """Authenticate a materialized lock/cache pair against qualification."""

    if {entry.name for entry in root.iterdir()} != {"Cargo.lock", "cargo-home"}:
        raise ValueError("materialized Cargo inputs contain unexpected entries")
    corridor.read_authenticated_lock(root / "Cargo.lock", qualification)
    cache = corridor.cargo_cache_tree_fingerprint(root / "cargo-home")
    if cache != corridor.expected_cache_tree(qualification):
        raise ValueError("materialized Cargo cache tree differs from qualification")


def prepare(
    qualification_record: corridor.QualificationRecord,
    output_root: Path,
    outer: bytes | Path,
) -> Path:
    """Materialize and atomically publish one new reviewed input root."""

    qualification = qualification_record.value
    output = output_root.absolute()
    parent = output.parent.resolve(strict=True)
    if output != parent / output.name or output.name in ("", ".", ".."):
        raise ValueError("--output-root must be a normalized path")
    if os.path.lexists(output):
        verify_materialized(output.resolve(strict=True), qualification)
        return output.resolve(strict=True)
    staging = parent / f".{output.name}.prepare-{os.getpid()}-{os.urandom(8).hex()}"
    bundle_file = parent / f".{output.name}.bundle-{os.getpid()}-{os.urandom(8).hex()}"
    staging.mkdir(mode=0o700)
    staging_identity = (staging.stat().st_dev, staging.stat().st_ino)
    output_identity: tuple[int, int] | None = None
    complete = False
    try:
        inner_bundle(outer, qualification, bundle_file)
        extract_bundle(bundle_file, staging)
        verify_materialized(staging, qualification)
        corridor.assert_qualification_unchanged(qualification_record)
        output.mkdir(mode=0o700)
        output_identity = (output.stat().st_dev, output.stat().st_ino)
        os.rename(staging / "Cargo.lock", output / "Cargo.lock")
        os.rename(staging / "cargo-home", output / "cargo-home")
        published = output.resolve(strict=True)
        verify_materialized(published, qualification)
        corridor.assert_qualification_unchanged(qualification_record)
        complete = True
        return published
    finally:
        if staging.exists() and (staging.stat().st_dev, staging.stat().st_ino) == staging_identity:
            shutil.rmtree(staging)
        bundle_file.unlink(missing_ok=True)
        if (
            not complete
            and output_identity is not None
            and output.exists()
            and (output.stat().st_dev, output.stat().st_ino) == output_identity
        ):
            shutil.rmtree(output)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        # This is intentionally first: pending review cannot create directories,
        # inspect credentials, or make a network request.
        qualification = corridor.load_qualification(args.qualification)
        output = args.output_root.absolute()
        if os.path.lexists(output):
            verify_materialized(output.resolve(strict=True), qualification.value)
            corridor.assert_qualification_unchanged(qualification)
            prepared = output.resolve(strict=True)
        else:
            maximum = qualification.value.cargo_cache_bundle_bytes + MAX_OUTER_OVERHEAD
            artifact_file: Path
            temporary_artifact: Path | None = None
            if args.artifact_zip is not None:
                artifact_file = args.artifact_zip.absolute()
                _stable_archive_identity(artifact_file, maximum)
            else:
                token = os.environ.get("IROHA_CI_ARTIFACT_TOKEN")
                if not token:
                    raise ValueError("IROHA_CI_ARTIFACT_TOKEN is required")
                temporary_artifact = output.parent.resolve(strict=True) / (
                    f".{output.name}.outer-{os.getpid()}-{os.urandom(8).hex()}"
                )
                downloaded = download_artifact(
                    args.repository,
                    qualification.value.artifact_id,
                    token,
                    maximum,
                    temporary_artifact,
                )
                assert isinstance(downloaded, Path)
                artifact_file = downloaded
            try:
                prepared = prepare(qualification, output, artifact_file)
            finally:
                if temporary_artifact is not None:
                    temporary_artifact.unlink(missing_ok=True)
        print(
            json.dumps(
                {
                    "cargo_home": str(prepared / "cargo-home"),
                    "cargo_lock": str(prepared / "Cargo.lock"),
                    "qualification_sha256": qualification.source.sha256,
                },
                sort_keys=True,
            )
        )
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        print(f"prepare_authenticated_cargo_inputs: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
