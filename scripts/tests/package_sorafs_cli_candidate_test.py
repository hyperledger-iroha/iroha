"""Adversarial tests for deterministic SoraFS CLI candidate packaging."""

from __future__ import annotations

from functools import cache
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import stat
import subprocess
import tarfile
import tempfile
from typing import BinaryIO

import pytest

from scripts import package_sorafs_cli_candidate as candidate


VERSION = "1.2.3-rc.1"
LINUX_TARGET = "x86_64-unknown-linux-gnu"
WINDOWS_TARGET = "x86_64-pc-windows-msvc"
MACOS_TARGET = "aarch64-apple-darwin"


@cache
def _windows_executable(*, succeeds: bool, oversized: bool) -> bytes:
    """Build a self-contained PE test program once for each smoke outcome."""
    size = candidate.MAX_SMOKE_OUTPUT_BYTES + 1 if oversized else 14
    source = f"""
        //! Native command fixture for verifying the extracted release archive.
        fn main() {{
            assert_eq!(std::env::args().nth(1).as_deref(), Some("--help"));
            print!("{{}}", "x".repeat({size}));
            std::process::exit({0 if succeeds else 7});
        }}
    """
    with tempfile.TemporaryDirectory() as temporary:
        binary = Path(temporary) / "candidate.exe"
        subprocess.run(
            ["rustc", "--crate-name", "candidate", "-C", "strip=debuginfo", "-o", str(binary), "-"],
            input=source,
            text=True,
            cwd=temporary,
            check=True,
        )
        payload = binary.read_bytes()
        assert payload.startswith(b"MZ")
        return payload


def _write_executable(path: Path, *, succeeds: bool = True, oversized: bool = False) -> None:
    if os.name == "nt":
        path.write_bytes(_windows_executable(succeeds=succeeds, oversized=oversized))
        return
    exit_code = "0" if succeeds else "7"
    output = (
        f"python3 -c 'print(\"x\" * {candidate.MAX_SMOKE_OUTPUT_BYTES + 1})'\n"
        if oversized else 'if [ "${1:-}" = "--help" ]; then printf "candidate help\\n"; fi\n'
    )
    path.write_text(f"#!/bin/sh\n{output}exit {exit_code}\n", encoding="utf-8")
    path.chmod(0o755)


def _write_candidate(root: Path, *, target: str = LINUX_TARGET) -> None:
    suffix = candidate.TARGET_SUFFIXES[target]
    root.mkdir(parents=True)
    for binary in ("sorafs_cli", "sorafs_fetch", "iroha"):
        _write_executable(root / f"{binary}{suffix}")
        (root / f"{binary}.help.txt").write_text(
            f"{binary} help\n", encoding="utf-8"
        )
    (root / "version-map.toml").write_text(
        f'release_version = "{VERSION}"\n', encoding="utf-8"
    )
    (root / "ROLLBACK-YANK.md").write_text(
        "# Rollback and yank\nPreserve signed evidence.\n", encoding="utf-8"
    )
    (root / "CHANGELOG.md").write_text("# Changelog\n\n- verified\n", encoding="utf-8")
    (root / "LICENSE").write_text("Test license\n", encoding="utf-8")
    validator = root / "iroha-cli"
    validator.mkdir()
    package_name = f"iroha-{VERSION}-{target}"
    (validator / f"{package_name}.tar.gz").write_bytes(b"deterministic validator")
    (validator / f"{package_name}.tar.gz.sha256").write_text(
        f"{'a' * 64}  {package_name}.tar.gz\n", encoding="utf-8"
    )
    (validator / f"{package_name}.manifest.json").write_text(
        '{"schema_version":1}\n', encoding="utf-8"
    )
    (validator / f"{package_name}.manifest.json.sha256").write_text(
        f"{'b' * 64}  {package_name}.manifest.json\n", encoding="utf-8"
    )
    (validator / f"{package_name}.sha256").write_text(
        f"{'c' * 64}  iroha{suffix}\n", encoding="utf-8"
    )
    stage = validator / package_name
    stage.mkdir()
    _write_executable(stage / f"iroha{suffix}")
    (stage / "HELP.txt").write_text("validator help\n", encoding="utf-8")
    include = stage / "include"
    include.mkdir()
    (include / "sorafs_reference.h").write_text(
        "/* checked header */\n", encoding="utf-8"
    )
    (stage / "smoke.advert.json").write_text("{}\n", encoding="utf-8")
    (stage / "smoke.bundle.json").write_text("{}\n", encoding="utf-8")
    signer_inventory = candidate._signer_inventory(target)
    if target == WINDOWS_TARGET:
        (root / candidate.WINDOWS_SIGNER_POLICY).write_text(
            "Windows external software signer is unsupported.\n", encoding="utf-8"
        )
    else:
        _write_executable(root / candidate.SIGNER_BINARY)
        alias = root / candidate.BROKER_ALIAS
        alias.parent.mkdir(parents=True)
        _write_executable(alias)
        for relative in sorted(
            signer_inventory
            - {
                candidate.SIGNER_BINARY,
                candidate.BROKER_ALIAS,
            }
        ):
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f"checked release asset: {relative}\n", encoding="utf-8")
            if relative.endswith("sorafs-external-software-signer-launchd-v1"):
                path.chmod(0o755)


def _package(
    input_dir: Path,
    output_dir: Path,
    *,
    target: str = LINUX_TARGET,
) -> dict[str, object]:
    return candidate.package_candidate(
        input_dir=input_dir,
        output_dir=output_dir,
        version=VERSION,
        target=target,
    )


def test_candidate_archive_is_reproducible_and_clean_smoked(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    first = _package(input_dir, tmp_path / "first")

    for path in input_dir.rglob("*"):
        if path.is_file():
            os.utime(path, (1_900_000_000, 1_900_000_000))
    second = _package(input_dir, tmp_path / "second")

    assert first["status"] == "verified"
    assert first["clean_smoke_binary_count"] == 5
    assert first["archive_sha256"] == second["archive_sha256"]
    assert first["manifest_sha256"] == second["manifest_sha256"]

    archive_name = str(first["archive"])
    first_archive = tmp_path / "first" / archive_name
    second_archive = tmp_path / "second" / archive_name
    assert first_archive.read_bytes() == second_archive.read_bytes()
    assert hashlib.sha256(first_archive.read_bytes()).hexdigest() == first[
        "archive_sha256"
    ]

    with tarfile.open(first_archive, mode="r:gz") as archive:
        members = archive.getmembers()
        assert all(member.mtime == 0 for member in members)
        assert all(member.uid == 0 and member.gid == 0 for member in members)
        assert all(member.uname == "" and member.gname == "" for member in members)
        manifest_member = archive.extractfile(
            f"sorafs-cli-{VERSION}-{LINUX_TARGET}/PACKAGE-MANIFEST.json"
        )
        assert manifest_member is not None
        manifest = json.load(manifest_member)
    assert manifest["schema"] == candidate.SCHEMA
    assert manifest["payload_file_count"] == first["payload_file_count"]
    assert manifest["external_software_signer"] == {
        "packaged": True,
        "broker_alias": candidate.BROKER_ALIAS,
        "binary": candidate.SIGNER_BINARY,
        "windows_supported": False,
    }
    assert [row["path"] for row in manifest["files"]] == sorted(
        row["path"] for row in manifest["files"]
    )
    binary_row = next(row for row in manifest["files"] if row["path"] == "sorafs_cli")
    assert binary_row["mode"] == "0755"


def test_candidate_archive_uses_windows_binary_names(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir, target=WINDOWS_TARGET)
    payload = b"preserve\r\n\x1a\x00\xff\nbytes"
    (input_dir / "LICENSE").write_bytes(payload)
    summary = _package(input_dir, tmp_path / "out", target=WINDOWS_TARGET)
    repeated = _package(input_dir, tmp_path / "repeat", target=WINDOWS_TARGET)
    assert repeated == summary
    for name in ("archive", "manifest"):
        output = tmp_path / "out" / str(summary[name])
        expected = hashlib.sha256(output.read_bytes()).hexdigest()
        assert expected == summary[f"{name}_sha256"]
        assert output.with_name(output.name + ".sha256").read_bytes() == (
            f"{expected}  {output.name}\n".encode("ascii")
        )
    archive = tmp_path / "out" / str(summary["archive"])
    with tarfile.open(archive, mode="r:gz") as package:
        names = {member.name for member in package.getmembers()}
        manifest_member = package.extractfile(
            f"sorafs-cli-{VERSION}-{WINDOWS_TARGET}/PACKAGE-MANIFEST.json"
        )
        assert manifest_member is not None
        manifest = json.load(manifest_member)
        license_member = package.extractfile(f"sorafs-cli-{VERSION}-{WINDOWS_TARGET}/LICENSE")
        assert license_member is not None and license_member.read() == payload
    prefix = f"sorafs-cli-{VERSION}-{WINDOWS_TARGET}"
    assert f"{prefix}/sorafs_cli.exe" in names
    assert f"{prefix}/sorafs_fetch.exe" in names
    assert f"{prefix}/iroha.exe" in names
    assert f"{prefix}/{candidate.WINDOWS_SIGNER_POLICY}" in names
    assert not any("sorafs_external_software_signer" in name for name in names)
    assert not any("runtime-provider-broker-v1" in name for name in names)
    assert summary["clean_smoke_binary_count"] == 3
    assert manifest["external_software_signer"] == {
        "packaged": False,
        "broker_alias": None,
        "binary": None,
        "windows_supported": False,
    }


@pytest.mark.parametrize("target", [MACOS_TARGET, "x86_64-apple-darwin"])
def test_candidate_archive_closes_macos_signer_launchd_inventory(
    tmp_path: Path, target: str,
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir, target=target)
    summary = _package(input_dir, tmp_path / "out", target=target)
    assert summary["clean_smoke_binary_count"] == 5
    archive = tmp_path / "out" / str(summary["archive"])
    with tarfile.open(archive, mode="r:gz") as package:
        names = {member.name for member in package.getmembers()}
    prefix = f"sorafs-cli-{VERSION}-{target}"
    for relative in candidate._signer_inventory(target):
        assert f"{prefix}/{relative}" in names

    # Compare against the shipped roles independently of the synthetic candidate.
    signer_dir = "external_software_signer/launchd"
    templates = Path(__file__).resolve().parents[2] / "configs/sorafs" / signer_dir
    expected = {path.name for path in templates.glob("*.plist")}
    assert expected and {
        Path(name).name for name in names
        if f"/{signer_dir}/" in name and name.endswith(".plist")
    } == expected
    retired = "org.hyperledger.iroha.sorafs-signer-stream-token.plist"
    assert retired not in expected
    (input_dir / candidate.SIGNER_ASSET_ROOT / signer_dir / retired).write_text(
        "unsupported signer", encoding="utf-8"
    )
    with pytest.raises(candidate.CandidateError, match="unexpected release files"):
        _package(input_dir, tmp_path / "with-retired-role", target=target)


def test_candidate_packager_rejects_signer_alias_substitution(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    (input_dir / candidate.BROKER_ALIAS).write_text(
        "#!/bin/sh\nexit 0\n", encoding="utf-8"
    )
    with pytest.raises(candidate.CandidateError, match="not byte-identical"):
        _package(input_dir, tmp_path / "out")


def test_candidate_packager_rejects_missing_signer_before_claiming_packaged(
    tmp_path: Path,
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    (input_dir / candidate.SIGNER_BINARY).unlink()
    with pytest.raises(candidate.CandidateError, match="missing required release files"):
        _package(input_dir, tmp_path / "out")


def test_windows_candidate_rejects_false_signer_smoke(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir, target=WINDOWS_TARGET)
    _write_executable(input_dir / "sorafs_external_software_signer.exe")
    with pytest.raises(candidate.CandidateError, match="unexpected release files"):
        _package(input_dir, tmp_path / "out", target=WINDOWS_TARGET)


def test_candidate_archive_accepts_reference_manifest_signature(
    tmp_path: Path,
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    package_name = f"iroha-{VERSION}-{LINUX_TARGET}"
    signature = (
        input_dir
        / "iroha-cli"
        / f"{package_name}.manifest.json.sig"
    )
    signature.write_bytes(b"\x01" * 64)

    summary = _package(input_dir, tmp_path / "out")
    archive = tmp_path / "out" / str(summary["archive"])
    with tarfile.open(archive, mode="r:gz") as package:
        assert (
            f"sorafs-cli-{VERSION}-{LINUX_TARGET}/"
            f"iroha-cli/{package_name}.manifest.json.sig"
            in {member.name for member in package.getmembers()}
        )


def test_candidate_packager_rejects_symlinked_payload(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    outside = tmp_path / "outside"
    outside.write_text("not candidate evidence\n", encoding="utf-8")
    (input_dir / "evidence-link").symlink_to(outside)
    with pytest.raises(candidate.CandidateError, match="regular file"):
        _package(input_dir, tmp_path / "out")


def test_candidate_packager_rejects_hardlinked_payload(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    os.link(input_dir / "version-map.toml", input_dir / "version-map-copy.toml")
    with pytest.raises(candidate.CandidateError, match="exactly one hard link"):
        _package(input_dir, tmp_path / "out")


@pytest.mark.skipif(os.name != "nt", reason="requires native NTFS junctions")
@pytest.mark.parametrize("location", ["input", "child", "output"])
def test_candidate_packager_refuses_windows_junctions(tmp_path: Path, location: str) -> None:
    source = tmp_path / "candidate"
    _write_candidate(source, target=WINDOWS_TARGET)
    output = tmp_path / "out"
    link = (source if location == "child" else tmp_path) / "junction"
    subprocess.run(
        ["cmd.exe", "/d", "/c", "mklink", "/J", str(link), str(tmp_path)],
        cwd=tmp_path,
        check=True,
        capture_output=True,
    )
    try:
        if location == "input":
            source = link / source.name
        if location == "output":
            output = link / output.name
        with pytest.raises(candidate.CandidateError, match="reparse points"):
            _package(source, output, target=WINDOWS_TARGET)
        assert not output.exists()
    finally:
        link.rmdir()


@pytest.mark.skipif(os.name != "nt", reason="requires Windows handle sharing")
def test_windows_archive_keeps_original_directory_names_and_file_bytes(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "候補"
    output = tmp_path / "exports" / "package"
    _write_candidate(source, target=WINDOWS_TARGET)
    binary = source / "iroha.exe"
    original_writer = candidate._write_archive

    def check_originals(*args: object, **kwargs: object) -> None:
        for directory in (source, source / "iroha-cli", output):
            with pytest.raises(PermissionError):
                directory.rename(tmp_path / "moved")
        descriptor = candidate._open_read_no_follow(binary)
        try:
            assert not os.get_inheritable(descriptor)
            with pytest.raises(PermissionError):
                binary.rename(tmp_path / "moved.exe")
            with pytest.raises(PermissionError), binary.open("ab"):
                pytest.fail("a competing writer opened the original")
        finally:
            os.close(descriptor)
        original_writer(*args, **kwargs)

    monkeypatch.setattr(candidate, "_write_archive", check_originals)
    assert _package(source, output, target=WINDOWS_TARGET)["status"] == "verified"
    source.rename(tmp_path / "moved-source")
    output.rename(tmp_path / "moved-output")


@pytest.mark.parametrize(
    "suffix", (".tar.gz", ".manifest.json", ".tar.gz.sha256", ".manifest.json.sha256")
)
def test_candidate_archive_refuses_concurrently_published_destination(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, suffix: str
) -> None:
    source = tmp_path / "candidate"
    output = tmp_path / "out"
    output.mkdir()
    _write_candidate(source, target=WINDOWS_TARGET)
    destination = output / f"sorafs-cli-{VERSION}-{WINDOWS_TARGET}{suffix}"
    original_hash = candidate._sha256

    def publish_during_hash(staged: BinaryIO) -> str:
        destination.write_bytes(b"concurrent output")
        return original_hash(staged)

    monkeypatch.setattr(candidate, "_sha256", publish_during_hash)
    with pytest.raises(FileExistsError):
        _package(source, output, target=WINDOWS_TARGET)
    assert destination.read_bytes() == b"concurrent output"
    assert list(output.iterdir()) == [destination]


def test_metadata_write_failure_leaves_no_archive_and_can_retry(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "candidate"
    output = tmp_path / "out"
    _write_candidate(source, target=WINDOWS_TARGET)
    write = candidate.exclusive_write_bytes

    def fail_last_write(path: Path, payload: bytes) -> None:
        if path.name.endswith(".manifest.json.sha256"):
            write(path, payload[:1])
            raise OSError("interrupted checksum")
        write(path, payload)

    with monkeypatch.context() as patch:
        patch.setattr(candidate, "exclusive_write_bytes", fail_last_write)
        with pytest.raises(OSError, match="interrupted checksum"):
            _package(source, output, target=WINDOWS_TARGET)
    assert not list(output.iterdir())
    assert _package(source, output, target=WINDOWS_TARGET)["status"] == "verified"
    assert len(list(output.iterdir())) == 4


@pytest.mark.parametrize("change", ["replace", "edit", "remove", "hardlink"])
def test_changed_manifest_aborts_publication_without_deleting_another_writers_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, change: str
) -> None:
    staging = tmp_path / "staging"
    staging.mkdir()
    manifest, checksum, archive = (tmp_path / name for name in ("manifest", "sha", "archive"))
    outputs = (manifest, checksum, archive)
    for path in (manifest, checksum):
        (staging / path.name).write_bytes(b"verified")
    publisher = candidate.windows if os.name == "nt" else os
    operation = "_publish_original" if os.name == "nt" else "link"
    publish = getattr(publisher, operation)
    link = os.link

    def swap_manifest(source: Path | int, destination: Path) -> None:
        if destination == archive:
            assert manifest.read_bytes() == checksum.read_bytes() == b"verified"
            if change == "replace":
                replacement = tmp_path / "replacement"
                replacement.write_bytes(b"replaced")
                replacement.replace(manifest)
            elif change == "edit":
                manifest.write_bytes(b"changed")
            elif change == "hardlink":
                link(manifest, tmp_path / "alias")
            else:
                manifest.unlink()
        publish(source, destination)

    monkeypatch.setattr(publisher, operation, swap_manifest)
    with pytest.raises(candidate.CandidateError, match="changed during publication"):
        with candidate._publish_candidate(staging, outputs) as staged:
            staged.write(b"verified")
    assert not archive.exists() and not checksum.exists()
    if change == "hardlink":
        assert not manifest.exists()
        assert (tmp_path / "alias").read_bytes() == b"verified"
    elif change == "remove":
        assert not manifest.exists()
    else:
        assert manifest.read_bytes() == (b"replaced" if change == "replace" else b"changed")


@pytest.mark.skipif(os.name != "nt", reason="requires NTFS creator custody")
def test_windows_archive_retains_verified_bytes_until_publication(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "candidate"
    output = tmp_path / "配布"
    _write_candidate(source, target=WINDOWS_TARGET)
    original_hash = candidate._sha256

    def check_verified_bytes(archive: BinaryIO) -> str:
        digest = original_hash(archive)
        staged, = output.glob("*.tmp")
        with pytest.raises(PermissionError):
            staged.write_bytes(b"post-verification replacement")
        with pytest.raises(PermissionError):
            staged.rename(output / "displaced")
        return digest

    monkeypatch.setattr(candidate, "_sha256", check_verified_bytes)
    summary = _package(source, output, target=WINDOWS_TARGET)
    published = output / str(summary["archive"])
    assert hashlib.sha256(published.read_bytes()).hexdigest() == summary["archive_sha256"]
    assert not list(output.glob("*.tmp"))


@pytest.mark.skipif(os.name != "nt", reason="requires NTFS creator custody")
def test_windows_archive_failure_discards_only_its_creator(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "candidate"
    output = tmp_path / "out"
    _write_candidate(source, target=WINDOWS_TARGET)

    def refuse_smoke(*args: object, **kwargs: object) -> None:
        staged, = output.glob("*.tmp")
        with pytest.raises(PermissionError):
            staged.unlink()
        raise candidate.CandidateError("fixture refusal")

    with monkeypatch.context() as patch:
        patch.setattr(candidate, "_safe_extract_and_smoke", refuse_smoke)
        with pytest.raises(candidate.CandidateError, match="fixture refusal"):
            _package(source, output, target=WINDOWS_TARGET)
    assert not list(output.iterdir())
    assert _package(source, output, target=WINDOWS_TARGET)["status"] == "verified"


def test_candidate_packager_rejects_overlapping_output(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    with pytest.raises(candidate.CandidateError, match="must not overlap"):
        _package(input_dir, input_dir / "dist")


def test_candidate_output_separation_respects_windows_drives_and_case() -> None:
    source = PureWindowsPath("D:/workspace/candidate")
    candidate._check_separation(source, PureWindowsPath("C:/runner/temp"))
    for destination in ("d:/WORKSPACE", "D:/Workspace/Candidate", "D:/workspace/candidate/out"):
        with pytest.raises(candidate.CandidateError, match="must not overlap"):
            candidate._check_separation(source, PureWindowsPath(destination))


def test_candidate_packager_rejects_payload_mutation_between_scan_and_archive(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    original_write_archive = candidate._write_archive

    def mutate_then_archive(*args: object, **kwargs: object) -> None:
        (input_dir / "version-map.toml").write_text(
            f'release_version = "{VERSION}"\n# mutated\n',
            encoding="utf-8",
        )
        original_write_archive(*args, **kwargs)

    monkeypatch.setattr(candidate, "_write_archive", mutate_then_archive)
    with pytest.raises(candidate.CandidateError, match="changed before archiving"):
        _package(input_dir, tmp_path / "out")


def test_candidate_packager_rejects_missing_release_inventory(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    (input_dir / "ROLLBACK-YANK.md").unlink()
    with pytest.raises(candidate.CandidateError, match="ROLLBACK-YANK.md"):
        _package(input_dir, tmp_path / "out")


def test_candidate_packager_rejects_unexpected_release_inventory(
    tmp_path: Path,
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    (input_dir / "unreviewed.txt").write_text("unexpected\n", encoding="utf-8")
    with pytest.raises(candidate.CandidateError, match="unexpected release files"):
        _package(input_dir, tmp_path / "out")


def test_candidate_packager_rejects_version_map_mismatch_without_outputs(
    tmp_path: Path,
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    (input_dir / "version-map.toml").write_text(
        'release_version = "1.2.3-rc.2"\n', encoding="utf-8"
    )
    output_dir = tmp_path / "out"

    with pytest.raises(
        candidate.CandidateError, match="does not match candidate --version"
    ):
        _package(input_dir, output_dir)

    assert not output_dir.exists()


@pytest.mark.parametrize("version", ("01.2.3", "1.2", "release-1.2.3", "1.2.3-rc.01"))
def test_candidate_packager_rejects_noncanonical_semver_without_outputs(
    tmp_path: Path, version: str
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    output_dir = tmp_path / "out"

    with pytest.raises(candidate.CandidateError, match="canonical SemVer"):
        candidate.package_candidate(
            input_dir=input_dir,
            output_dir=output_dir,
            version=version,
            target=LINUX_TARGET,
        )

    assert not output_dir.exists()


@pytest.mark.parametrize(
    ("payload", "message"),
    (
        ('release_version = "unterminated\n', "valid UTF-8 TOML"),
        ("schema_version = 1\n", "must declare top-level release_version"),
        ("release_version = 123\n", "release_version must be a string"),
        (
            f'release_version = "{VERSION}"\nrelease_version = "{VERSION}"\n',
            "valid UTF-8 TOML",
        ),
    ),
    ids=("malformed", "missing", "non-string", "duplicate"),
)
def test_candidate_packager_rejects_invalid_version_map_without_outputs(
    tmp_path: Path, payload: str, message: str
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    (input_dir / "version-map.toml").write_text(payload, encoding="utf-8")
    output_dir = tmp_path / "out"

    with pytest.raises(candidate.CandidateError, match=message):
        _package(input_dir, output_dir)

    assert not output_dir.exists()


def test_candidate_packager_rejects_oversized_version_map_without_outputs(
    tmp_path: Path,
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    (input_dir / "version-map.toml").write_bytes(
        b"#" * (candidate.MAX_VERSION_MAP_BYTES + 1)
    )
    output_dir = tmp_path / "out"

    with pytest.raises(candidate.CandidateError, match="exceeds the byte ceiling"):
        _package(input_dir, output_dir)

    assert not output_dir.exists()


def test_candidate_packager_fails_before_publication_when_clean_smoke_fails(
    tmp_path: Path,
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    _write_executable(input_dir / "sorafs_fetch", succeeds=False)
    output_dir = tmp_path / "out"
    with pytest.raises(candidate.CandidateError, match="clean-consumer smoke failed"):
        _package(input_dir, output_dir)
    assert not list(output_dir.glob("sorafs-cli-*"))


def test_candidate_packager_rejects_unbounded_clean_smoke_output(
    tmp_path: Path,
) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    _write_executable(input_dir / "sorafs_cli", oversized=True)
    output_dir = tmp_path / "out"
    with pytest.raises(candidate.CandidateError, match="invalid bounded output"):
        _package(input_dir, output_dir)
    assert not list(output_dir.glob("sorafs-cli-*"))


def test_smoke_bound_measures_the_output_even_if_the_writer_seeks_back(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "candidate"
    _write_candidate(source, target=WINDOWS_TARGET)

    def write_and_rewind(command, *, stdout, **kwargs):
        stdout.write(b"x" * (candidate.MAX_SMOKE_OUTPUT_BYTES + 1))
        stdout.seek(1)
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(subprocess, "run", write_and_rewind)
    with pytest.raises(candidate.CandidateError, match="invalid bounded output"):
        _package(source, tmp_path / "out", target=WINDOWS_TARGET)
    assert not list((tmp_path / "out").iterdir())


def test_candidate_packager_rejects_symlinked_output_directory(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    actual_output = tmp_path / "actual-output"
    actual_output.mkdir()
    output_link = tmp_path / "output-link"
    output_link.symlink_to(actual_output, target_is_directory=True)
    with pytest.raises(candidate.CandidateError, match="symlink components"):
        _package(input_dir, output_link)


def test_candidate_archive_normalizes_non_binary_file_modes(tmp_path: Path) -> None:
    input_dir = tmp_path / "candidate"
    _write_candidate(input_dir)
    package_name = f"iroha-{VERSION}-{LINUX_TARGET}"
    source = input_dir / "iroha-cli" / package_name / "HELP.txt"
    source.chmod(stat.S_IRUSR | stat.S_IWUSR)
    summary = _package(input_dir, tmp_path / "out")
    archive = tmp_path / "out" / str(summary["archive"])
    member_name = (
        f"sorafs-cli-{VERSION}-{LINUX_TARGET}/"
        f"iroha-cli/{package_name}/HELP.txt"
    )
    with tarfile.open(archive, mode="r:gz") as package:
        assert package.getmember(member_name).mode == 0o644
