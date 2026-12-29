"""Tests for the deterministic authenticated fuzz-input qualifier."""

from __future__ import annotations

import copy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import stat
import struct
import subprocess
import sys
import zipfile

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "qualify_authenticated_fuzz_inputs.py"
RUNNER = ROOT / "scripts" / "run_authenticated_fuzz.py"
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location(
    "qualify_authenticated_fuzz_inputs", SCRIPT
)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def _write(path: Path, payload: bytes, *, executable: bool = False) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(payload)
    path.chmod(0o700 if executable else 0o600)
    return path.resolve()


def _lock(path: Path, package: str) -> Path:
    return _write(
        path,
        (
            "version = 4\n\n"
            "[[package]]\n"
            f'name = "{package}"\n'
            'version = "0.1.0"\n'
        ).encode(),
    )


def _inputs(tmp_path: Path) -> dict[str, Path]:
    inputs = tmp_path / "inputs"
    norito_lock = _lock(inputs / "norito" / "Cargo.lock", "norito-fixture")
    ivm_lock = _lock(inputs / "ivm" / "Cargo.lock", "ivm-fixture")
    cargo_home = (inputs / "cargo-home").resolve()
    _write(cargo_home / "git" / "db" / "repo" / "objects" / "aa" / "blob", b"git-db")
    _write(
        cargo_home / "registry" / "cache" / "index" / "fixture.crate",
        b"registry-archive",
    )
    toolchain = (inputs / MODULE.TOOLCHAIN_LEAF).resolve()
    for tool in ("cargo", "rustc", "rustdoc", "rustfmt"):
        _write(toolchain / "bin" / tool, f"{tool}-payload".encode(), executable=True)
    _write(toolchain / "lib" / "libfixture.rlib", b"toolchain-library")
    _write(toolchain / "manifest.txt", b"mixed-root-file")
    rustup = _write(inputs / "tools" / "rustup", b"rustup-payload", executable=True)
    cargo_fuzz = _write(
        inputs / "tools" / "cargo-fuzz", b"cargo-fuzz-payload", executable=True
    )
    return {
        "norito_lock": norito_lock,
        "ivm_lock": ivm_lock,
        "cargo_home": cargo_home,
        "toolchain": toolchain,
        "rustup": rustup,
        "cargo_fuzz": cargo_fuzz,
    }


def _bundle_args(inputs: dict[str, Path], output: Path) -> list[str]:
    return [
        "bundle",
        "--norito-cargo-lock",
        str(inputs["norito_lock"]),
        "--ivm-cargo-lock",
        str(inputs["ivm_lock"]),
        "--cargo-home",
        str(inputs["cargo_home"]),
        "--rustup-toolchain",
        str(inputs["toolchain"]),
        "--rustup",
        str(inputs["rustup"]),
        "--cargo-fuzz",
        str(inputs["cargo_fuzz"]),
        "--out",
        str(output),
    ]


def _build(tmp_path: Path) -> tuple[Path, dict[str, Path]]:
    inputs = _inputs(tmp_path)
    output_dir = tmp_path / "output"
    output_dir.mkdir()
    output = output_dir / MODULE.BUNDLE_NAME
    assert MODULE.run(_bundle_args(inputs, output)) == 0
    return output.resolve(), inputs


def _outer(path: Path, bundle: Path, *, extra: bool = False) -> Path:
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as archive:
        archive.write(bundle, MODULE.BUNDLE_NAME)
        if extra:
            archive.writestr("unexpected.txt", b"unexpected")
    return path


def _fake_download(
    outer: Path, calls: list[tuple[str, str, str]]
):
    def download(
        repository: str,
        artifact_id: str,
        token: str,
        maximum: int,
        destination: Path,
    ) -> Path:
        assert maximum == MODULE.MAX_BUNDLE_BYTES + MODULE.MAX_OUTER_OVERHEAD
        calls.append((repository, artifact_id, token))
        shutil.copyfile(outer, destination)
        return destination

    return download


def test_bundle_is_deterministic_and_inspector_reuses_exact_semantics(
    tmp_path: Path,
) -> None:
    inputs = _inputs(tmp_path)
    first_dir = tmp_path / "first"
    second_dir = tmp_path / "second"
    first_dir.mkdir()
    second_dir.mkdir()
    first = first_dir / MODULE.BUNDLE_NAME
    second = second_dir / MODULE.BUNDLE_NAME

    assert MODULE.run(_bundle_args(inputs, first)) == 0
    assert MODULE.run(_bundle_args(inputs, second)) == 0
    assert first.read_bytes() == second.read_bytes()

    inspection = MODULE.inspect_bundle(first, working_directory=tmp_path)
    try:
        assert inspection.identity == MODULE._bundle_identity(first)
        assert inspection.cargo_cache.files == 2
        assert inspection.cargo_cache.records >= inspection.cargo_cache.files + 2
        assert inspection.toolchain.files == 6
        assert inspection.locks["norito"].sha256 != inspection.locks["ivm"].sha256
        assert inspection.cargo_fuzz.executable is True
        assert inspection.rustup.executable is True
        assert set(inspection.embedded_tools) == {"cargo", "rustc", "rustdoc"}
        MODULE._assert_inspection_unchanged(inspection)
    finally:
        MODULE.cleanup_inspection(inspection)

    with zipfile.ZipFile(first) as archive:
        infos = archive.infolist()
        assert [info.filename for info in infos] == sorted(
            (info.filename for info in infos),
            key=lambda name: name.rstrip("/").encode("utf-8"),
        )
        assert all(info.date_time == MODULE.FIXED_ZIP_TIME for info in infos)
        assert all(info.compress_type == zipfile.ZIP_STORED for info in infos)
        assert all(info.create_system == 3 for info in infos)


def test_qualify_downloads_the_exact_coordinate_and_emits_a_closed_candidate(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, _inputs_map = _build(tmp_path)
    artifact_dir = tmp_path / "artifact"
    artifact_dir.mkdir()
    outer = _outer(artifact_dir / "artifact.zip", bundle)
    calls: list[tuple[str, str, str]] = []
    monkeypatch.setattr(
        MODULE.artifact_transport,
        "download_artifact",
        _fake_download(outer, calls),
    )
    monkeypatch.setenv("IROHA_CI_ARTIFACT_TOKEN", "runtime-token")
    candidate = tmp_path / "candidate.json"
    commit = "a" * 40
    source_manifest = "b" * 64

    assert (
        MODULE.run(
            [
                "qualify",
                "--repository",
                "hyperledger/iroha",
                "--source-commit",
                commit,
                "--workspace-source-manifest-sha256",
                source_manifest,
                "--artifact-id",
                "987654",
                "--reviewed-by",
                "independent-reviewer",
                "--out",
                str(candidate),
            ]
        )
        == 0
    )
    assert calls == [("hyperledger/iroha", "987654", "runtime-token")]
    assert "IROHA_CI_ARTIFACT_TOKEN" not in os.environ
    document = MODULE.load_candidate(candidate)
    assert document["qualification"] == "qualified"
    assert document["reason"] is None
    assert document["required_source_commit"] == commit
    assert document["workspace_source_manifest_sha256"] == source_manifest
    assert document["input_bundle"] == {
        "artifact_id": "987654",
        "bytes": bundle.stat().st_size,
        "format": "deterministic-zip-v1",
        "sha256": MODULE._bundle_identity(bundle).sha256,
    }
    assert document["fuzz_workspaces"]["norito"]["lock"]["bytes"] > 0
    assert document["fuzz_workspaces"]["ivm"]["lock"]["bytes"] > 0
    assert document["nightly_toolchain"]["tree"]["records"] >= 5
    assert document["cargo_cache"]["normalized_tree"]["records"] >= 4
    assert b"runtime-token" not in candidate.read_bytes()

    # The transport candidate is valid, but the workload adapter remains
    # deliberately disabled until its separate executor review.
    with pytest.raises(
        ValueError, match="qualified nightly fuzz inputs are unsupported"
    ):
        MODULE.contract.load_pending_qualification(candidate)


def test_qualification_refuses_existing_output_before_artifact_lookup(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    candidate = tmp_path / "candidate.json"
    candidate.write_text("incumbent\n", encoding="utf-8")
    called = False

    def forbidden(*args, **kwargs):  # noqa: ANN002, ANN003, ANN202
        nonlocal called
        called = True
        raise AssertionError("artifact lookup must not start")

    monkeypatch.setattr(MODULE, "download_actions_bundle", forbidden)
    monkeypatch.setenv("IROHA_CI_ARTIFACT_TOKEN", "runtime-token")

    with pytest.raises(FileExistsError, match="refusing to replace"):
        MODULE.run(
            [
                "qualify",
                "--repository",
                "hyperledger/iroha",
                "--source-commit",
                "a" * 40,
                "--workspace-source-manifest-sha256",
                "b" * 64,
                "--artifact-id",
                "1",
                "--reviewed-by",
                "reviewer",
                "--out",
                str(candidate),
            ]
        )
    assert called is False
    assert candidate.read_text(encoding="utf-8") == "incumbent\n"


def test_actions_artifact_requires_one_exact_named_inner_bundle(
    tmp_path: Path,
) -> None:
    bundle, _inputs_map = _build(tmp_path)
    artifact_dir = tmp_path / "artifacts"
    artifact_dir.mkdir()
    extra = _outer(artifact_dir / "extra.zip", bundle, extra=True)
    wrong = artifact_dir / "wrong.zip"
    with zipfile.ZipFile(wrong, "w") as archive:
        archive.write(bundle, "wrong-name.zip")

    for index, outer in enumerate((extra, wrong)):
        with pytest.raises(ValueError, match="exactly one"):
            MODULE.extract_actions_bundle(outer, tmp_path / f"inner-{index}")
        assert not (tmp_path / f"inner-{index}").exists()


@pytest.mark.parametrize("mutation", ("lock", "expanded-cache", "tool-mode"))
def test_bundle_rejects_unauthenticated_input_shapes(
    tmp_path: Path, mutation: str
) -> None:
    inputs = _inputs(tmp_path)
    if mutation == "lock":
        inputs["norito_lock"].write_text("version = 3\n", encoding="utf-8")
    elif mutation == "expanded-cache":
        _write(inputs["cargo_home"] / "registry" / "src" / "expanded.rs", b"source")
    else:
        inputs["cargo_fuzz"].chmod(0o600)
    output_dir = tmp_path / "output"
    output_dir.mkdir()
    output = output_dir / MODULE.BUNDLE_NAME

    with pytest.raises(ValueError, match="v4|expanded source|must be executable"):
        MODULE.run(_bundle_args(inputs, output))
    assert not output.exists()


def test_inspector_rejects_mode_or_inventory_drift(tmp_path: Path) -> None:
    bundle, _inputs_map = _build(tmp_path)
    mutated = tmp_path / "mutated.zip"
    with zipfile.ZipFile(bundle) as source, zipfile.ZipFile(
        mutated, "w", compression=zipfile.ZIP_STORED
    ) as output:
        for original in source.infolist():
            payload = source.read(original)
            info = copy.copy(original)
            if original.filename == "tools/cargo-fuzz":
                info.external_attr = (stat.S_IFREG | 0o600) << 16
            output.writestr(info, payload)

    with pytest.raises(ValueError, match="mode is not canonical"):
        MODULE.inspect_bundle(mutated, working_directory=tmp_path)


@pytest.mark.parametrize(
    ("mutation", "message"),
    (
        ("archive-comment", "archive comment"),
        ("member-comment", "metadata is not canonical|deterministically encoded"),
        ("member-extra", "deterministically encoded"),
        ("compression", "deterministically encoded"),
        ("unknown-flag", "flags are not canonical"),
        ("local-header", "canonical byte encoding"),
        ("trailing-bytes", "invalid ZIP end record|canonical byte encoding"),
    ),
)
def test_inspector_rejects_noncanonical_zip_bytes(
    tmp_path: Path, mutation: str, message: str
) -> None:
    bundle, _inputs_map = _build(tmp_path)
    mutated = tmp_path / f"{mutation}.zip"
    if mutation == "trailing-bytes":
        mutated.write_bytes(bundle.read_bytes() + b"noncanonical-trailer")
    elif mutation in {"unknown-flag", "local-header"}:
        payload = bytearray(bundle.read_bytes())
        with zipfile.ZipFile(bundle) as archive:
            first = archive.infolist()[0]
            central_offset = archive.start_dir
        if mutation == "unknown-flag":
            struct.pack_into("<H", payload, first.header_offset + 6, 0x40)
            struct.pack_into("<H", payload, central_offset + 8, 0x40)
        else:
            struct.pack_into("<H", payload, first.header_offset + 4, 21)
        mutated.write_bytes(payload)
    else:
        with zipfile.ZipFile(bundle) as source, zipfile.ZipFile(
            mutated, "w", compression=zipfile.ZIP_STORED
        ) as output:
            for index, original in enumerate(source.infolist()):
                info = copy.copy(original)
                if index == 0 and mutation == "member-comment":
                    info.comment = b"comment"
                if index == 0 and mutation == "member-extra":
                    info.extra = b"\xfe\xca\x00\x00"
                if index == 0 and mutation == "compression":
                    info.compress_type = zipfile.ZIP_DEFLATED
                output.writestr(info, source.read(original))
            if mutation == "archive-comment":
                output.comment = b"comment"

    with pytest.raises(ValueError, match=message):
        MODULE.inspect_bundle(mutated, working_directory=tmp_path)


def test_member_path_requires_exact_lexical_normalization() -> None:
    for unsafe in (
        "cargo-home/git//db",
        "cargo-home/git/db//",
        "cargo-home/./git",
    ):
        with pytest.raises(ValueError, match="unsafe path"):
            MODULE._member_path(unsafe)


def test_toolchain_fingerprints_never_use_the_buffering_runtime_helper(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    def forbidden(*args, **kwargs):  # noqa: ANN002, ANN003, ANN202
        raise AssertionError("buffering toolchain fingerprint must not run")

    monkeypatch.setattr(
        MODULE.corridor, "toolchain_tree_fingerprint", forbidden
    )
    bundle, _inputs_map = _build(tmp_path)
    inspection = MODULE.inspect_bundle(bundle, working_directory=tmp_path)
    MODULE.cleanup_inspection(inspection)


def test_bundle_identity_rejects_a_path_swap_before_open(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, _inputs_map = _build(tmp_path)
    saved = tmp_path / "saved-original.zip"
    replacement = tmp_path / "replacement.zip"
    shutil.copyfile(bundle, replacement)
    with replacement.open("ab") as output:
        output.write(b"different")
    real_open = os.open
    raced = False

    def swapping_open(path, flags, *args, **kwargs):  # noqa: ANN001, ANN002, ANN003
        nonlocal raced
        if not raced and Path(path) == bundle:
            raced = True
            bundle.rename(saved)
            replacement.rename(bundle)
        return real_open(path, flags, *args, **kwargs)

    monkeypatch.setattr(MODULE.os, "open", swapping_open)
    with pytest.raises(ValueError, match="changed before it was opened"):
        MODULE._bundle_identity(bundle)
    assert saved.exists()


@pytest.mark.parametrize("failure", ("swap", "after-link"))
def test_verified_publish_rejects_swaps_and_rolls_back_output(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    failure: str,
) -> None:
    temporary = _write(tmp_path / "temporary", b"reviewed-payload")
    output = tmp_path / "published"
    expected = temporary.read_bytes()
    real_publish = MODULE.cargo_inputs._publish_one
    displaced = tmp_path / "displaced"

    def failing_publish(source: Path, destination: Path) -> None:
        if failure == "swap":
            source.rename(displaced)
            _write(source, b"unreviewed-payload")
            real_publish(source, destination)
            return
        real_publish(source, destination)
        raise OSError("fault after link")

    monkeypatch.setattr(MODULE.cargo_inputs, "_publish_one", failing_publish)
    with pytest.raises((OSError, ValueError), match="wrong inode|fault after link"):
        MODULE._publish_verified(
            temporary,
            output,
            expected_bytes=len(expected),
            expected_sha256=hashlib.sha256(expected).hexdigest(),
            maximum=1024,
            validator=lambda _path: None,
        )
    assert not output.exists()
    if failure == "swap":
        assert displaced.read_bytes() == expected


def test_cleanup_refuses_a_replacement_tree_without_deleting_it(
    tmp_path: Path,
) -> None:
    owned = tmp_path / "owned"
    owned.mkdir()
    _write(owned / "owned.txt", b"owned")
    metadata = owned.stat()
    identity = (metadata.st_dev, metadata.st_ino)
    displaced = tmp_path / "displaced-owned"
    owned.rename(displaced)
    owned.mkdir()
    replacement = _write(owned / "replacement.txt", b"replacement")

    with pytest.raises(ValueError, match="root changed identity"):
        MODULE._remove_owned_tree(owned, identity)
    assert replacement.read_bytes() == b"replacement"
    assert (displaced / "owned.txt").read_bytes() == b"owned"


def test_actions_extraction_does_not_remove_an_incumbent_destination(
    tmp_path: Path,
) -> None:
    bundle, _inputs_map = _build(tmp_path)
    outer = _outer(tmp_path / "artifact.zip", bundle)
    incumbent = _write(tmp_path / "incumbent", b"keep-me")

    with pytest.raises(FileExistsError):
        MODULE.extract_actions_bundle(outer, incumbent)
    assert incumbent.read_bytes() == b"keep-me"


def test_inspector_enforces_tree_record_and_member_byte_limits(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, _inputs_map = _build(tmp_path)
    original_cache_records = MODULE.MAX_CACHE_RECORDS
    monkeypatch.setattr(MODULE, "MAX_CACHE_RECORDS", 1)
    with pytest.raises(ValueError, match="too many records"):
        MODULE.inspect_bundle(bundle, working_directory=tmp_path)

    monkeypatch.setattr(MODULE, "MAX_CACHE_RECORDS", original_cache_records)
    monkeypatch.setattr(MODULE, "MAX_MEMBER_BYTES", 8)
    with pytest.raises(ValueError, match="member exceeds its byte limit"):
        MODULE.inspect_bundle(bundle, working_directory=tmp_path)


def test_candidate_validator_rejects_fixed_contract_or_identity_drift(
    tmp_path: Path,
) -> None:
    bundle, _inputs_map = _build(tmp_path)
    inspection = MODULE.inspect_bundle(bundle, working_directory=tmp_path)
    try:
        candidate = MODULE.qualification_document(
            source_commit="a" * 40,
            source_manifest_sha256="b" * 64,
            artifact_id="42",
            reviewed_by="reviewer",
            inspection=inspection,
        )
    finally:
        MODULE.cleanup_inspection(inspection)

    changed_contract = copy.deepcopy(candidate)
    changed_contract["execution_contract"]["cargo"]["net_offline"] = False
    with pytest.raises(ValueError, match="reserved schema contract"):
        MODULE.validate_candidate_document(changed_contract)

    for path, replacement in (
        (("schema_version",), True),
        (("execution_contract", "cargo", "install_allowed"), 0),
        (("execution_contract", "cargo", "net_offline"), 1),
        (("execution_contract", "source", "exact_commit_required"), 1),
    ):
        aliased_type = copy.deepcopy(candidate)
        target = aliased_type
        for key in path[:-1]:
            target = target[key]
        target[path[-1]] = replacement
        with pytest.raises(ValueError, match="reserved schema contract"):
            MODULE.validate_candidate_document(aliased_type)

    missing_digest = copy.deepcopy(candidate)
    missing_digest["rustup"]["sha256"] = None
    with pytest.raises(ValueError, match="SHA-256"):
        MODULE.validate_candidate_document(missing_digest)

    impossible_tree = copy.deepcopy(candidate)
    impossible_tree["nightly_toolchain"]["tree"]["files"] = 1
    with pytest.raises(ValueError, match="toolchain tree counts"):
        MODULE.validate_candidate_document(impossible_tree)

    overbound_artifact = copy.deepcopy(candidate)
    overbound_artifact["input_bundle"]["artifact_id"] = str(
        MODULE.MAX_ARTIFACT_ID + 1
    )
    with pytest.raises(ValueError, match="artifact ID"):
        MODULE.validate_candidate_document(overbound_artifact)


def test_artifact_id_parser_enforces_signed_64_bit_boundary() -> None:
    base = [
        "qualify",
        "--repository",
        "hyperledger/iroha",
        "--source-commit",
        "a" * 40,
        "--workspace-source-manifest-sha256",
        "b" * 64,
        "--artifact-id",
    ]
    suffix = ["--reviewed-by", "reviewer", "--out", "/tmp/candidate.json"]
    parsed = MODULE.parse_args(
        [*base, str(MODULE.MAX_ARTIFACT_ID), *suffix]
    )
    assert parsed.artifact_id == str(MODULE.MAX_ARTIFACT_ID)
    with pytest.raises(SystemExit):
        MODULE.parse_args(
            [*base, str(MODULE.MAX_ARTIFACT_ID + 1), *suffix]
        )


def test_manifest_operation_uses_the_shared_full_source_identity(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    expected = {
        "source_commit": "a" * 40,
        "workspace_source_manifest": {
            "bytes": 123,
            "deleted": 0,
            "files": 9,
            "sha256": "b" * 64,
        },
    }
    calls: list[tuple[Path, str]] = []

    def source_identity(root: Path, commit: str) -> dict[str, object]:
        calls.append((root, commit))
        return expected

    monkeypatch.setattr(
        MODULE.authenticated_source_identity,
        "source_identity_document",
        source_identity,
    )
    assert (
        MODULE.run(
            [
                "manifest",
                "--root",
                str(tmp_path),
                "--source-commit",
                "a" * 40,
            ]
        )
        == 0
    )
    assert calls == [(tmp_path, "a" * 40)]
    assert json.loads(capsys.readouterr().out) == expected


def test_cli_has_no_local_bundle_qualification_or_workload_surface() -> None:
    qualify_help = subprocess.run(
        [sys.executable, str(SCRIPT), "qualify", "--help"],
        cwd=ROOT,
        check=False,
        capture_output=True,
        text=True,
    )
    assert qualify_help.returncode == 0
    assert "--artifact-id" in qualify_help.stdout
    assert "--bundle" not in qualify_help.stdout
    source = SCRIPT.read_text(encoding="utf-8")
    for forbidden in ("cargo install", "cargo fuzz run", "subprocess.Popen"):
        assert forbidden not in source
    runner_source = RUNNER.read_text(encoding="utf-8")
    assert "qualified nightly fuzz inputs are unsupported" in runner_source
