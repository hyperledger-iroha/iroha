"""Tests for the closed SoraFS CLI release-manifest inventory."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path

import pytest

from scripts import generate_sorafs_cli_release_manifest as release_manifest


VERSION = "1.2.3"
COMMIT = "ab" * 20
REPOSITORY = "hyperledger/iroha"
REF = "refs/tags/sorafs-cli-v1.2.3"
WINDOWS_TARGET = "x86_64-pc-windows-msvc"
WINDOWS_POLICY = "WINDOWS-UNSUPPORTED-EXTERNAL-SOFTWARE-SIGNER.md"
WINDOWS_NOTICE = (
    Path(__file__).resolve().parents[2]
    / "configs/sorafs/external_software_signer/WINDOWS-UNSUPPORTED.md"
)


def _write_checksums(candidate: Path) -> None:
    checksums = []
    for path in sorted(candidate.rglob("*")):
        if path.is_file() and path.name != "SHA256SUMS":
            relative = path.relative_to(candidate).as_posix()
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            checksums.append(f"{digest}  {relative}\n")
    (candidate / "SHA256SUMS").write_text("".join(checksums), encoding="utf-8")


def _write_candidates(root: Path, version: str = VERSION) -> None:
    for index, target in enumerate(release_manifest.TARGETS):
        candidate = root / f"sorafs-cli-{version}-{target}"
        payload_paths = release_manifest.required_candidate_payload_paths(
            version,
            target,
        )
        if target == WINDOWS_TARGET:
            # The workflow stages this notice even if the aggregate inventory drifts.
            payload_paths.add(WINDOWS_POLICY)
        for relative in sorted(payload_paths):
            path = candidate / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            if relative == WINDOWS_POLICY:
                path.write_bytes(WINDOWS_NOTICE.read_bytes())
                continue
            if relative == "iroha.exe":
                # Windows text-mode reads would fold CRLF and stop at Ctrl-Z.
                path.write_bytes(b"MZ\r\n\x1a\xff")
                continue
            prefix = (
                "common"
                if relative in release_manifest.COMMON_TARGET_FILES
                else str(index)
            )
            payload = (
                f'release_version = "{version}"\n'
                if relative == "version-map.toml"
                else f"{prefix}:{relative}\n"
            )
            path.write_bytes(payload.encode())
        _write_checksums(candidate)


@pytest.fixture
def candidates(tmp_path_factory: pytest.TempPathFactory) -> Path:
    # Leave room for the Unix systemd drop-in names on MAX_PATH Windows hosts.
    root = tmp_path_factory.mktemp("cli")
    _write_candidates(root)
    return root


def _build(root: Path) -> dict[str, object]:
    return release_manifest.build_manifest(
        root,
        version=VERSION,
        commit=COMMIT,
        repository=REPOSITORY,
        ref=REF,
    )


def test_manifest_is_canonical_deterministic_and_checks_exact_inventory(
    tmp_path: Path,
    candidates: Path,
) -> None:
    first = release_manifest.canonical_payload(_build(candidates))
    second = release_manifest.canonical_payload(_build(candidates))
    assert first == second
    assert first == (
        json.dumps(json.loads(first), indent=2, sort_keys=True) + "\n"
    ).encode()
    decoded = json.loads(first)
    assert decoded["schema"] == release_manifest.SCHEMA
    assert decoded["targets"] == list(release_manifest.TARGETS)
    expected_artifact_count = sum(
        len(release_manifest.required_candidate_payload_paths(VERSION, target))
        + 1
        for target in release_manifest.TARGETS
    )
    assert decoded["artifact_count"] == expected_artifact_count
    assert len(decoded["artifacts"]) == expected_artifact_count
    windows = {
        entry["path"]: entry["sha256"]
        for entry in decoded["artifacts"]
        if entry["target"] == WINDOWS_TARGET
    }
    # 21 payloads, six platform archive files, four scan reports and SHA256SUMS.
    assert len(windows) == 32
    notice = f"sorafs-cli-{VERSION}-{WINDOWS_TARGET}/{WINDOWS_POLICY}"
    assert windows[notice] == hashlib.sha256(WINDOWS_NOTICE.read_bytes()).hexdigest()

    manifest = tmp_path / "release_manifest.json"
    assert (
        release_manifest.main(
            [
                "create",
                "--artifacts-dir",
                str(candidates),
                "--version",
                VERSION,
                "--commit",
                COMMIT,
                "--repository",
                REPOSITORY,
                "--ref",
                REF,
                "--output",
                str(manifest),
            ]
        )
        == 0
    )
    assert manifest.read_bytes() == first
    assert (
        release_manifest.main(
            [
                "check",
                "--artifacts-dir",
                str(candidates),
                "--version",
                VERSION,
                "--commit",
                COMMIT,
                "--repository",
                REPOSITORY,
                "--ref",
                REF,
                "--manifest",
                str(manifest),
            ]
        )
        == 0
    )


def test_check_rejects_candidate_tampering(tmp_path: Path, candidates: Path) -> None:
    manifest = tmp_path / "release_manifest.json"
    manifest.write_bytes(release_manifest.canonical_payload(_build(candidates)))

    target = release_manifest.TARGETS[0]
    (candidates / f"sorafs-cli-{VERSION}-{target}" / "sorafs_cli").write_bytes(
        b"tampered\n"
    )
    assert (
        release_manifest.main(
            [
                "check",
                "--artifacts-dir",
                str(candidates),
                "--version",
                VERSION,
                "--commit",
                COMMIT,
                "--repository",
                REPOSITORY,
                "--ref",
                REF,
                "--manifest",
                str(manifest),
            ]
        )
        == 1
    )


@pytest.mark.parametrize(
    "mutation",
    [
        "missing-target",
        "extra-root",
        "incomplete-sums",
        "missing-required",
        "unexpected-candidate-file",
        "empty-scan-evidence",
    ],
)
def test_manifest_rejects_open_inventory(candidates: Path, mutation: str) -> None:
    target = release_manifest.TARGETS[0]
    candidate = candidates / f"sorafs-cli-{VERSION}-{target}"
    if mutation == "missing-target":
        for path in sorted(candidate.rglob("*"), reverse=True):
            if path.is_dir():
                path.rmdir()
            else:
                path.unlink()
        candidate.rmdir()
    elif mutation == "extra-root":
        (candidates / "unreviewed.txt").write_text("unexpected", encoding="utf-8")
    elif mutation == "incomplete-sums":
        (candidate / "SHA256SUMS").write_text(
            (candidate / "SHA256SUMS").read_text(encoding="utf-8").splitlines(
                keepends=True
            )[0],
            encoding="utf-8",
        )
    elif mutation == "missing-required":
        (candidate / "ROLLBACK-YANK.md").unlink()
        checksum_lines = (
            candidate / "SHA256SUMS"
        ).read_text(encoding="utf-8").splitlines(keepends=True)
        (candidate / "SHA256SUMS").write_text(
            "".join(
                line
                for line in checksum_lines
                if not line.endswith("  ROLLBACK-YANK.md\n")
            ),
            encoding="utf-8",
        )
    elif mutation == "unexpected-candidate-file":
        unexpected = candidate / "unreviewed.bin"
        unexpected.write_bytes(b"not part of the release contract")
        digest = hashlib.sha256(unexpected.read_bytes()).hexdigest()
        with (candidate / "SHA256SUMS").open("a", encoding="utf-8") as handle:
            handle.write(f"{digest}  unreviewed.bin\n")
    else:
        empty = candidate / f"sorafs-cli-{target}.spdx.json"
        empty.write_bytes(b"")
        checksum_lines = (
            candidate / "SHA256SUMS"
        ).read_text(encoding="utf-8").splitlines(keepends=True)
        empty_relative = empty.relative_to(candidate).as_posix()
        empty_digest = hashlib.sha256(b"").hexdigest()
        (candidate / "SHA256SUMS").write_text(
            "".join(
                f"{empty_digest}  {empty_relative}\n"
                if line.endswith(f"  {empty_relative}\n")
                else line
                for line in checksum_lines
            ),
            encoding="utf-8",
        )

    with pytest.raises(release_manifest.ManifestError):
        _build(candidates)


@pytest.mark.parametrize(
    ("target", "remove", "insert"),
    [
        (WINDOWS_TARGET, WINDOWS_POLICY, None),
        (WINDOWS_TARGET, WINDOWS_POLICY, f"platform-archive/{WINDOWS_POLICY}"),
        (WINDOWS_TARGET, None, "sorafs_external_software_signer.exe"),
        (WINDOWS_TARGET, None, "libexec/iroha-runtime-provider-broker-v1.exe"),
        ("x86_64-unknown-linux-gnu", "sorafs_external_software_signer", None),
        ("aarch64-apple-darwin", "libexec/iroha-runtime-provider-broker-v1", None),
        ("x86_64-apple-darwin", None, WINDOWS_POLICY),
    ],
)
def test_manifest_rejects_wrong_signer_inventory_even_when_checksummed(
    candidates: Path, target: str, remove: str | None, insert: str | None
) -> None:
    candidate = candidates / f"sorafs-cli-{VERSION}-{target}"
    if remove:
        (candidate / remove).unlink()
    if insert:
        path = candidate / insert
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(WINDOWS_NOTICE.read_bytes())
    _write_checksums(candidate)

    with pytest.raises(release_manifest.ManifestError, match="file inventory mismatch"):
        _build(candidates)


def test_manifest_rejects_symlink_and_hardlink_candidates(candidates: Path) -> None:
    target = release_manifest.TARGETS[0]
    candidate = candidates / f"sorafs-cli-{VERSION}-{target}"
    symlink = candidate / "linked"
    symlink.symlink_to(candidate / "sorafs_cli")
    with pytest.raises(release_manifest.ManifestError, match="symlink"):
        _build(candidates)
    symlink.unlink()

    directory_symlink = candidate / "linked-directory"
    directory_symlink.symlink_to(
        candidate / "platform-archive",
        target_is_directory=True,
    )
    with pytest.raises(release_manifest.ManifestError, match="symlink"):
        _build(candidates)
    directory_symlink.unlink()

    hardlink = candidate / "hardlinked"
    os.link(candidate / "sorafs_cli", hardlink)
    with pytest.raises(release_manifest.ManifestError, match="hard link"):
        _build(candidates)


def test_manifest_rejects_release_wide_file_drift_across_targets(
    candidates: Path,
) -> None:
    target = release_manifest.TARGETS[-1]
    candidate = candidates / f"sorafs-cli-{VERSION}-{target}"
    common_file = candidate / "version-map.toml"
    common_file.write_bytes(
        f'release_version = "{VERSION}"\n# substituted target-specific map\n'.encode()
    )
    common_digest = hashlib.sha256(common_file.read_bytes()).hexdigest()
    checksum_lines = (
        candidate / "SHA256SUMS"
    ).read_text(encoding="utf-8").splitlines(keepends=True)
    (candidate / "SHA256SUMS").write_text(
        "".join(
            f"{common_digest}  version-map.toml\n"
            if line.endswith("  version-map.toml\n")
            else line
            for line in checksum_lines
        ),
        encoding="utf-8",
    )

    with pytest.raises(release_manifest.ManifestError, match="differ across"):
        _build(candidates)


def test_manifest_rejects_embedded_version_map_mismatch(candidates: Path) -> None:
    target = release_manifest.TARGETS[0]
    candidate = candidates / f"sorafs-cli-{VERSION}-{target}"
    version_map = candidate / "version-map.toml"
    version_map.write_text('release_version = "9.9.9"\n', encoding="utf-8")
    digest = hashlib.sha256(version_map.read_bytes()).hexdigest()
    checksum = candidate / "SHA256SUMS"
    checksum.write_text(
        "".join(
            f"{digest}  version-map.toml\n"
            if line.endswith("  version-map.toml\n")
            else line
            for line in checksum.read_text(encoding="utf-8").splitlines(keepends=True)
        ),
        encoding="utf-8",
    )

    with pytest.raises(release_manifest.ManifestError, match="manifest version"):
        _build(candidates)


@pytest.mark.parametrize("version", ("01.2.3", "1.2", "release-1.2.3", "1.2.3-rc.01"))
def test_manifest_rejects_noncanonical_semver(
    candidates: Path, version: str
) -> None:
    with pytest.raises(release_manifest.ManifestError, match="canonical SemVer"):
        release_manifest.build_manifest(
            candidates,
            version=version,
            commit=COMMIT,
            repository=REPOSITORY,
            ref=REF,
        )


def test_tag_binds_the_exact_version_including_build_metadata(
    tmp_path_factory: pytest.TempPathFactory,
) -> None:
    tmp_path = tmp_path_factory.mktemp("cli")
    version = "1.0.0-rc.10+001"
    ref = f"refs/tags/sorafs-cli-v{version}"
    _write_candidates(tmp_path, version)
    metadata = dict(version=version, commit=COMMIT, repository=REPOSITORY)
    manifest = release_manifest.build_manifest(tmp_path, ref=ref, **metadata)
    assert manifest["version"] == version and manifest["ref"] == ref
    for other in (REF, ref.removesuffix("+001"), "refs/tags/other"):
        with pytest.raises(release_manifest.ManifestError, match="tag"):
            release_manifest.build_manifest(tmp_path, ref=other, **metadata)
    release_manifest._validate_metadata(version, COMMIT, REPOSITORY, "refs/heads/optimizations")


def test_manifest_candidate_discovery_enforces_depth_limit(
    candidates: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    target = release_manifest.TARGETS[0]
    candidate = candidates / f"sorafs-cli-{VERSION}-{target}"
    (candidate / "platform-archive/too-deep").mkdir()
    monkeypatch.setattr(release_manifest, "MAX_CANDIDATE_TREE_DEPTH", 1)

    with pytest.raises(release_manifest.ManifestError, match="depth limit"):
        _build(candidates)


def test_manifest_candidate_discovery_enforces_entry_limit(
    candidates: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(release_manifest, "MAX_ENTRIES_PER_TARGET", 3)

    with pytest.raises(release_manifest.ManifestError, match="3-entry limit"):
        _build(candidates)
