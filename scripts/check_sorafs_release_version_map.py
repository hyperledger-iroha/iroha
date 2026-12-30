#!/usr/bin/env python3
"""Validate the SoraFS cross-package first-release version map."""

from __future__ import annotations

import argparse
import json
import os
import re
import stat
import sys
import xml.etree.ElementTree as ET
from pathlib import Path, PurePosixPath
from typing import Any

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.10 and earlier use the pinned backport.
    import tomli as tomllib


SCHEMA = "sorafs.release.version_map.v1"
SUPPORTED_ECOSYSTEMS = frozenset(
    {"cargo", "gradle-property", "msbuild", "npm", "plain-semver", "python"}
)
REQUIRED_PACKAGE_CONTRACTS: dict[str, tuple[str, str, str | None]] = {
    "iroha-android-java": (
        "gradle-property",
        "java/iroha_android/gradle.properties",
        "irohaAndroidVersion",
    ),
    "iroha-js": ("npm", "javascript/iroha_js/package.json", None),
    "iroha-python": ("python", "python/iroha_python/pyproject.toml", None),
    "iroha-sdk-csharp": (
        "msbuild",
        "csharp/src/Hyperledger.Iroha.Sdk/Hyperledger.Iroha.Sdk.csproj",
        None,
    ),
    "iroha-sdk-kotlin": (
        "gradle-property",
        "kotlin/gradle.properties",
        "irohaSdkVersion",
    ),
    "iroha-swift": ("plain-semver", "IrohaSwift/VERSION", None),
    "iroha-torii-client": (
        "python",
        "python/iroha_torii_client/pyproject.toml",
        None,
    ),
    "norito-java": (
        "gradle-property",
        "java/norito_java/gradle.properties",
        "noritoJavaVersion",
    ),
    "sorafs-car": ("cargo", "crates/sorafs_car/Cargo.toml", None),
    "sorafs-chunker": ("cargo", "crates/sorafs_chunker/Cargo.toml", None),
    "sorafs-manifest": ("cargo", "crates/sorafs_manifest/Cargo.toml", None),
    "sorafs-node": ("cargo", "crates/sorafs_node/Cargo.toml", None),
    "sorafs-orchestrator": (
        "cargo",
        "crates/sorafs_orchestrator/Cargo.toml",
        None,
    ),
}
RELEASE_PACKAGE_IDS = frozenset(
    {"sorafs-car", "sorafs-chunker", "sorafs-manifest", "sorafs-orchestrator"}
)
# One grammar for the version map, platform archives and release manifest.
# Numeric prerelease identifiers use the core number rule. Identifiers with
# a letter or hyphen and all build identifiers may start with zeroes.
_NUMBER = r"(?:0|[1-9][0-9]*)"
_PRERELEASE = rf"(?:{_NUMBER}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
SEMVER_RE = re.compile(
    rf"{_NUMBER}\.{_NUMBER}\.{_NUMBER}"
    rf"(?:-{_PRERELEASE}(?:\.{_PRERELEASE})*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\Z"
)


def is_release_version(value: object) -> bool:
    """Apply the native CLI packager's 128-byte token limit to the ASCII release label."""
    return isinstance(value, str) and len(value) <= 128 and SEMVER_RE.fullmatch(value) is not None


def _json_object_without_duplicate_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    """Build one JSON object while rejecting ambiguous duplicate members."""

    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("package metadata JSON contains a duplicate key")
        result[key] = value
    return result


def _is_link(metadata: os.stat_result) -> bool:
    """Treat NTFS junctions and other reparse points as indirect paths."""

    return stat.S_ISLNK(metadata.st_mode) or bool(
        getattr(metadata, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
    )


def _read_bytes_no_follow(path: Path) -> bytes:
    """Read a regular file without following a final-component symlink."""

    if os.name == "nt":
        if __package__:
            from . import release_artifact_windows as windows
        else:
            import release_artifact_windows as windows

        metadata = path.lstat()
        if _is_link(metadata):
            raise OSError("version source must not be a reparse point")
        if not stat.S_ISREG(metadata.st_mode):
            raise ValueError("version source must be a regular file")
        _, payload = windows.read(
            path.parent, path.name, max_size=None, return_payload=True, allow_empty=True
        )
        if payload is None:
            raise OSError("missing version source payload")
        return payload

    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    try:
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode):
            raise ValueError("version source must be a regular file")
        chunks: list[bytes] = []
        while True:
            chunk = os.read(descriptor, 1024 * 1024)
            if not chunk:
                return b"".join(chunks)
            chunks.append(chunk)
    finally:
        os.close(descriptor)


def _require_regular_repo_file(root: Path, relative: object) -> Path:
    """Return a canonical repository file after rejecting path aliases."""

    if not isinstance(relative, str) or not relative:
        raise ValueError("package path must be a non-empty string")
    if "\\" in relative or ":" in relative or "%" in relative:
        raise ValueError("package path contains a forbidden separator or encoding")
    logical = PurePosixPath(relative)
    if (
        not logical.parts
        or logical.is_absolute()
        or logical.as_posix() != relative
        or ".." in logical.parts
    ):
        raise ValueError("package path must be a canonical repository-relative path")

    current = root
    for index, component in enumerate(logical.parts):
        current = current / component
        try:
            metadata = current.lstat()
        except FileNotFoundError as error:
            raise ValueError("package version source is missing") from error
        if _is_link(metadata):
            raise ValueError("package path must not contain symlinks")
        if index + 1 < len(logical.parts):
            if not stat.S_ISDIR(metadata.st_mode):
                raise ValueError("package path parent must be a directory")
        elif not stat.S_ISREG(metadata.st_mode):
            raise ValueError("package version source must be a regular file")
    return current


def _read_declared_version(
    path: Path,
    ecosystem: str,
    version_key: str | None = None,
) -> str:
    """Extract a package version using the package ecosystem's native format."""

    payload = _read_bytes_no_follow(path)
    if ecosystem == "npm":
        document = json.loads(
            payload,
            object_pairs_hook=_json_object_without_duplicate_keys,
        )
        version = document.get("version") if isinstance(document, dict) else None
    elif ecosystem == "cargo":
        document = tomllib.loads(payload.decode("utf-8"))
        package = document.get("package")
        version = package.get("version") if isinstance(package, dict) else None
    elif ecosystem == "python":
        document = tomllib.loads(payload.decode("utf-8"))
        project = document.get("project")
        version = project.get("version") if isinstance(project, dict) else None
    elif ecosystem == "msbuild":
        root = ET.fromstring(payload)
        versions = [
            node.text.strip()
            for node in root.iter()
            if node.tag.rsplit("}", 1)[-1] == "Version" and node.text
        ]
        if len(versions) != 1:
            raise ValueError("msbuild package Version must occur exactly once")
        version = versions[0]
    elif ecosystem == "gradle-property":
        if version_key is None or re.fullmatch(r"[A-Za-z][A-Za-z0-9.]{0,63}", version_key) is None:
            raise ValueError("gradle-property package requires a canonical version_key")
        matches: list[str] = []
        for raw_line in payload.decode("utf-8").splitlines():
            line = raw_line.strip()
            if not line or line.startswith(("#", "!")) or "=" not in line:
                continue
            key, candidate = line.split("=", 1)
            if key.strip() == version_key:
                matches.append(candidate.strip())
        if len(matches) != 1:
            raise ValueError("gradle-property version_key must occur exactly once")
        version = matches[0]
    elif ecosystem == "plain-semver":
        text = payload.decode("ascii")
        candidate = text.removesuffix("\n")
        version = candidate if text in {candidate, f"{candidate}\n"} else None
    else:
        raise ValueError(f"unsupported package ecosystem: {ecosystem}")
    if not isinstance(version, str) or not SEMVER_RE.fullmatch(version):
        raise ValueError(f"{ecosystem} package declares an invalid or missing version")
    return version


def validate_version_map(
    root: Path,
    map_relative: str = "release/version-map.toml",
    *,
    required_package_contracts: (
        dict[str, tuple[str, str, str | None]] | None
    ) = REQUIRED_PACKAGE_CONTRACTS,
    release_package_ids: frozenset[str] | None = RELEASE_PACKAGE_IDS,
) -> dict[str, Any]:
    """Validate the version map and return its schema-closed summary."""

    map_path = _require_regular_repo_file(root, map_relative)
    document = tomllib.loads(_read_bytes_no_follow(map_path).decode("utf-8"))
    if set(document) != {"schema_version", "release_version", "packages"}:
        raise ValueError("version map must use the schema-closed top-level contract")
    if type(document["schema_version"]) is not int or document["schema_version"] != 1:
        raise ValueError("version map schema_version must equal integer 1")

    release_version = document["release_version"]
    if not is_release_version(release_version):
        raise ValueError("release_version must be canonical SemVer of at most 128 bytes")
    packages = document["packages"]
    if not isinstance(packages, list) or not packages:
        raise ValueError("version map must declare at least one package")

    normalized: list[dict[str, str]] = []
    identifiers: set[str] = set()
    source_paths: set[str] = set()
    for index, package in enumerate(packages):
        if not isinstance(package, dict):
            raise ValueError(f"package row {index} must use the schema-closed contract")
        ecosystem = package.get("ecosystem")
        expected_fields = {"id", "ecosystem", "path", "version"}
        if ecosystem == "gradle-property":
            expected_fields.add("version_key")
        if set(package) != expected_fields:
            raise ValueError(f"package row {index} must use the schema-closed contract")
        identifier = package["id"]
        relative = package["path"]
        expected_version = package["version"]
        version_key = package.get("version_key")
        if not isinstance(identifier, str) or not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,63}", identifier):
            raise ValueError(f"package row {index} has an invalid id")
        if identifier in identifiers:
            raise ValueError(f"package row {index} duplicates an id")
        identifiers.add(identifier)
        if not isinstance(ecosystem, str) or ecosystem not in SUPPORTED_ECOSYSTEMS:
            raise ValueError(f"package row {index} has an unsupported ecosystem")
        if ecosystem == "gradle-property" and (
            not isinstance(version_key, str)
            or re.fullmatch(r"[A-Za-z][A-Za-z0-9.]{0,63}", version_key) is None
        ):
            raise ValueError(f"package row {index} has an invalid version_key")
        if not isinstance(expected_version, str) or not SEMVER_RE.fullmatch(expected_version):
            raise ValueError(f"package row {index} has an invalid version")
        if not isinstance(relative, str):
            raise ValueError(f"package row {index} has an invalid path")
        source = _require_regular_repo_file(root, relative)
        if relative in source_paths:
            raise ValueError(f"package row {index} duplicates a version source")
        source_paths.add(relative)
        actual_version = _read_declared_version(source, ecosystem, version_key)
        if actual_version != expected_version:
            raise ValueError(f"package row {index} version does not match its source")
        normalized_row = {
            "id": identifier,
            "ecosystem": ecosystem,
            "path": relative,
            "version": expected_version,
        }
        if ecosystem == "gradle-property":
            normalized_row["version_key"] = version_key
        normalized.append(normalized_row)

    if [row["id"] for row in normalized] != sorted(identifiers):
        raise ValueError("package rows must be sorted by id")
    if release_package_ids is not None:
        missing_release_packages = sorted(release_package_ids - identifiers)
        if missing_release_packages:
            raise ValueError(
                "version map omits required CLI release packages "
                f"{missing_release_packages}"
            )
        versions_by_id = {row["id"]: row["version"] for row in normalized}
        mismatched_release_packages = sorted(
            identifier
            for identifier in release_package_ids
            if versions_by_id[identifier] != release_version
        )
        if mismatched_release_packages:
            raise ValueError(
                "release_version must match every CLI release package version "
                f"(mismatched={mismatched_release_packages})"
            )
    if required_package_contracts is not None:
        required_ids = set(required_package_contracts)
        if identifiers != required_ids:
            missing = sorted(required_ids - identifiers)
            unexpected = sorted(identifiers - required_ids)
            raise ValueError(
                "version map package inventory does not match the required "
                f"first-release contract (missing={missing}, "
                f"unexpected={unexpected})"
            )
        for row in normalized:
            expected_ecosystem, expected_path, expected_version_key = (
                required_package_contracts[row["id"]]
            )
            actual_contract = (
                row["ecosystem"],
                row["path"],
                row.get("version_key"),
            )
            if actual_contract != (
                expected_ecosystem,
                expected_path,
                expected_version_key,
            ):
                raise ValueError(
                    f"package `{row['id']}` does not match its required "
                    "first-release ecosystem/path contract"
                )
    return {
        "schema": SCHEMA,
        "release_version": release_version,
        "package_count": len(normalized),
        "packages": normalized,
    }


def main(argv: list[str] | None = None) -> int:
    """Run the version-map validator."""

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--map", default="release/version-map.toml", help="repository-relative map path")
    arguments = parser.parse_args(argv)
    repository = Path(__file__).resolve().parent.parent
    try:
        summary = validate_version_map(repository, arguments.map)
    except (OSError, UnicodeError, ValueError, json.JSONDecodeError, tomllib.TOMLDecodeError, ET.ParseError) as error:
        print(f"error: invalid SoraFS release version map: {error}", file=sys.stderr)
        return 1
    print(json.dumps(summary, sort_keys=True, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
