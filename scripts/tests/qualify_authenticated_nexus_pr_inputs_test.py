"""Tests for deterministic two-pass Nexus offline-input qualification."""

from __future__ import annotations

import copy
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import zipfile

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts"
sys.path.insert(0, str(SCRIPTS))
SCRIPT = SCRIPTS / "qualify_authenticated_nexus_pr_inputs.py"
SPEC = importlib.util.spec_from_file_location(
    "qualify_authenticated_nexus_pr_inputs", SCRIPT
)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)
COMMIT = "1" * 40
SOURCE_SHA256 = "2" * 64
LOCK = (
    'version = 4\n\n[[package]]\nname = "fixture"\nversion = "0.1.0"\n'
).encode()


def _inputs(tmp_path: Path) -> tuple[Path, Path, Path]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    lock = tmp_path / "Cargo.lock"
    lock.write_bytes(LOCK)
    cargo = tmp_path / "cargo-home"
    (cargo / "git/db").mkdir(parents=True)
    (cargo / "registry/cache").mkdir(parents=True)
    (cargo / "git/db/repository").write_bytes(b"git-db\n")
    (cargo / "registry/cache/crate.crate").write_bytes(b"crate\n")
    toolchain = tmp_path / MODULE.TOOLCHAIN_DIRECTORY
    (toolchain / "bin").mkdir(parents=True)
    (toolchain / "lib").mkdir()
    for name in ("cargo", "rustc", "rustdoc"):
        path = toolchain / "bin" / name
        path.write_bytes(f"#!/bin/sh\n# {name}\n".encode())
        path.chmod(0o700)
    (toolchain / "lib/runtime").write_bytes(b"runtime\n")
    return lock, cargo, toolchain


def _build(
    directory: Path,
    suite: str,
    inputs: tuple[Path, Path, Path],
    *,
    commit: str = COMMIT,
    source_sha256: str = SOURCE_SHA256,
) -> Path:
    directory.mkdir(parents=True, exist_ok=True)
    output = directory / MODULE.nexus.BUNDLE_NAMES[suite]
    lock, cargo, toolchain = inputs
    assert MODULE.run(
        [
            "bundle",
            "--suite",
            suite,
            "--source-commit",
            commit,
            "--workspace-source-manifest-sha256",
            source_sha256,
            "--cargo-lock",
            str(lock),
            "--cargo-home",
            str(cargo),
            "--toolchain-root",
            str(toolchain),
            "--out",
            str(output),
        ]
    ) == 0
    return output


def _outer(path: Path, bundle: Path, *, member: str | None = None) -> None:
    name = member or bundle.name
    info = MODULE._zip_info(name, directory=False, size=bundle.stat().st_size)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as archive:
        archive.writestr(info, bundle.read_bytes())


def test_bundle_is_deterministic_inspectable_and_materializable(
    tmp_path: Path,
) -> None:
    inputs = _inputs(tmp_path / "inputs")
    left = _build(tmp_path / "left", "cross-dataspace", inputs)
    right = _build(tmp_path / "right", "cross-dataspace", inputs)
    assert left.read_bytes() == right.read_bytes()
    built = MODULE._bundle_identity(left)
    inspected = MODULE.inspect_bundle(left, suite="cross-dataspace")
    assert inspected.identity == built
    assert inspected.manifest["required_source_commit"] == COMMIT
    assert (
        inspected.manifest["workspace_source_manifest_sha256"] == SOURCE_SHA256
    )
    assert set(inspected.manifest["toolchain"]["tools"]) == {
        "cargo",
        "rustc",
        "rustdoc",
    }
    materialized = tmp_path / "materialized"
    assert MODULE.materialize_bundle(
        left, materialized, suite="cross-dataspace"
    ) == inspected
    assert (materialized / "Cargo.lock").read_bytes() == LOCK
    MODULE.verify_materialized_bundle(
        materialized,
        suite="cross-dataspace",
        expected_manifest=inspected.manifest,
    )


def test_suite_specific_bundle_cannot_be_mixed(tmp_path: Path) -> None:
    bundle = _build(tmp_path / "out", "cross-dataspace", _inputs(tmp_path / "in"))
    with pytest.raises(ValueError, match="wrong contract"):
        MODULE.inspect_bundle(bundle, suite="cross-lane")


def test_bundle_rejects_non_v4_lock(tmp_path: Path) -> None:
    inputs = list(_inputs(tmp_path / "in"))
    inputs[0].write_text(
        'version = 3\n\n[[package]]\nname = "x"\nversion = "0.1.0"\n'
    )
    with pytest.raises(ValueError, match="Cargo v4"):
        _build(tmp_path / "out", "cross-lane", tuple(inputs))


def test_bundle_requires_exact_executable_tools(tmp_path: Path) -> None:
    inputs = _inputs(tmp_path / "in")
    (inputs[2] / "bin/rustdoc").chmod(0o600)
    with pytest.raises(ValueError, match="executable bin/rustdoc"):
        _build(tmp_path / "out", "cross-lane", inputs)


@pytest.mark.skipif(os.name == "nt", reason="symlink fixture requires Unix")
def test_bundle_rejects_toolchain_links(tmp_path: Path) -> None:
    inputs = _inputs(tmp_path / "in")
    os.symlink("runtime", inputs[2] / "lib/alias")
    with pytest.raises(ValueError, match="contains a link"):
        _build(tmp_path / "out", "cross-lane", inputs)


def test_bundle_rejects_special_entries(tmp_path: Path) -> None:
    if not hasattr(os, "mkfifo"):
        pytest.skip("FIFO fixtures unavailable")
    inputs = _inputs(tmp_path / "in")
    os.mkfifo(inputs[2] / "lib/fifo")
    with pytest.raises(ValueError, match="special entry"):
        _build(tmp_path / "out", "cross-lane", inputs)


@pytest.mark.filterwarnings("ignore:Duplicate name:UserWarning")
def test_inspector_rejects_truncation_and_duplicate_members(tmp_path: Path) -> None:
    bundle = _build(tmp_path / "out", "cross-lane", _inputs(tmp_path / "in"))
    truncated = tmp_path / "truncated.zip"
    truncated.write_bytes(bundle.read_bytes()[:-10])
    with pytest.raises(zipfile.BadZipFile):
        MODULE.inspect_bundle(truncated, suite="cross-lane")

    duplicate = tmp_path / "duplicate.zip"
    with zipfile.ZipFile(bundle) as source, zipfile.ZipFile(
        duplicate, "w", compression=zipfile.ZIP_STORED
    ) as output:
        for info in source.infolist():
            output.writestr(info, source.read(info))
        first = source.infolist()[0]
        output.writestr(first, source.read(first))
    with pytest.raises(ValueError, match="duplicate members"):
        MODULE.inspect_bundle(duplicate, suite="cross-lane")


def test_actions_outer_requires_one_fixed_suite_member(tmp_path: Path) -> None:
    bundle = _build(
        tmp_path / "bundle", "cross-dataspace", _inputs(tmp_path / "in")
    )
    wrong = tmp_path / "wrong.zip"
    _outer(wrong, bundle, member="renamed.zip")
    with pytest.raises(ValueError, match="exactly one"):
        MODULE.extract_actions_bundle(
            wrong, tmp_path / "downloaded", suite="cross-dataspace"
        )
    extra = tmp_path / "extra.zip"
    _outer(extra, bundle)
    with zipfile.ZipFile(extra, "a") as archive:
        archive.writestr("extra", b"x")
    with pytest.raises(ValueError, match="central directory|exactly one"):
        MODULE.extract_actions_bundle(
            extra, tmp_path / "downloaded-extra", suite="cross-dataspace"
        )


def test_actions_outer_rejects_nul_truncated_member_name(tmp_path: Path) -> None:
    bundle = _build(
        tmp_path / "bundle", "cross-dataspace", _inputs(tmp_path / "in")
    )
    expected = MODULE.nexus.BUNDLE_NAMES["cross-dataspace"]
    unsafe = f"{expected}Xsuffix"
    outer = tmp_path / "nul-name.zip"
    _outer(outer, bundle, member=unsafe)
    payload = outer.read_bytes()
    marker = unsafe.encode()
    replacement = f"{expected}\0suffix".encode()
    assert len(marker) == len(replacement) and payload.count(marker) == 2
    outer.write_bytes(payload.replace(marker, replacement))
    with pytest.raises(ValueError, match="exactly one"):
        MODULE.extract_actions_bundle(
            outer, tmp_path / "downloaded", suite="cross-dataspace"
        )


def test_qualify_downloads_both_exact_artifacts_and_writes_candidate(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    inputs = _inputs(tmp_path / "in")
    bundles = {
        "101": _build(tmp_path / "dataspace", "cross-dataspace", inputs),
        "202": _build(tmp_path / "lane", "cross-lane", inputs),
    }
    outers: dict[str, Path] = {}
    for artifact_id, bundle in bundles.items():
        outer = tmp_path / f"outer-{artifact_id}.zip"
        _outer(outer, bundle)
        outers[artifact_id] = outer
    calls: list[tuple[str, str, str]] = []

    def download(
        repository: str,
        artifact_id: str,
        token: str,
        maximum: int,
        destination: Path,
    ) -> Path:
        assert maximum == MODULE.MAX_BUNDLE_BYTES + MODULE.MAX_OUTER_OVERHEAD
        calls.append((repository, artifact_id, token))
        destination.write_bytes(outers[artifact_id].read_bytes())
        return destination

    monkeypatch.setattr(MODULE.artifact_transport, "download_artifact", download)
    monkeypatch.setenv("IROHA_CI_ARTIFACT_TOKEN", "runtime-token")
    output = tmp_path / "candidate.json"
    assert MODULE.run(
        [
            "qualify",
            "--repository",
            "hyperledger/iroha",
            "--cross-dataspace-artifact-id",
            "101",
            "--cross-lane-artifact-id",
            "202",
            "--source-commit",
            COMMIT,
            "--workspace-source-manifest-sha256",
            SOURCE_SHA256,
            "--reviewed-by",
            "independent-reviewer",
            "--out",
            str(output),
        ]
    ) == 0
    assert calls == [
        ("hyperledger/iroha", "101", "runtime-token"),
        ("hyperledger/iroha", "202", "runtime-token"),
    ]
    assert "IROHA_CI_ARTIFACT_TOKEN" not in os.environ
    candidate = json.loads(output.read_text())
    assert candidate["qualification"] == "qualified"
    assert candidate["schema_version"] == 2
    assert candidate["suites"]["cross-dataspace"]["input_bundle"][
        "artifact_id"
    ] == "101"
    assert candidate["suites"]["cross-lane"]["input_bundle"][
        "artifact_id"
    ] == "202"
    assert all(
        suite["reviewed_by"] == "independent-reviewer"
        for suite in candidate["suites"].values()
    )
    # The pending runner deliberately rejects even a well-formed candidate
    # before resolving or starting a child.
    with pytest.raises(ValueError, match="qualified Nexus inputs are unsupported"):
        MODULE.nexus.load_pending(output)


def test_qualify_rejects_source_mismatch_and_preserves_output(
    tmp_path: Path,
) -> None:
    inputs = _inputs(tmp_path / "in")
    dataspace = _build(tmp_path / "dataspace", "cross-dataspace", inputs)
    lane = _build(
        tmp_path / "lane",
        "cross-lane",
        inputs,
        source_sha256="3" * 64,
    )
    inspections = {
        "cross-dataspace": MODULE.inspect_bundle(
            dataspace, suite="cross-dataspace"
        ),
        "cross-lane": MODULE.inspect_bundle(lane, suite="cross-lane"),
    }
    with pytest.raises(ValueError, match="cross-lane bundle source identity differs"):
        MODULE.qualification_document(
            inspections,
            {"cross-dataspace": "101", "cross-lane": "202"},
            source_commit=COMMIT,
            workspace_source_manifest_sha256=SOURCE_SHA256,
            reviewed_by="reviewer",
        )


def test_cli_has_no_local_bundle_qualification_escape() -> None:
    with pytest.raises(SystemExit):
        MODULE.parse_args(
            [
                "qualify",
                "--repository",
                "hyperledger/iroha",
                "--cross-dataspace-artifact-id",
                "1",
                "--cross-lane-artifact-id",
                "2",
                "--source-commit",
                COMMIT,
                "--workspace-source-manifest-sha256",
                SOURCE_SHA256,
                "--reviewed-by",
                "reviewer",
                "--bundle",
                "local.zip",
                "--out",
                "candidate.json",
            ]
        )


def _git(root: Path, *args: str) -> str:
    return subprocess.check_output(
        ["git", *args], cwd=root, text=True, stderr=subprocess.STDOUT
    ).strip()


def test_manifest_binds_one_clean_exact_full_source_tree(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    _git(root, "init", "-q")
    _git(root, "config", "user.name", "Nexus Test")
    _git(root, "config", "user.email", "nexus@example.invalid")
    (root / "Cargo.toml").write_text('[workspace]\nmembers = []\n')
    (root / "source.txt").write_text("source\n")
    _git(root, "add", "Cargo.toml", "source.txt")
    _git(root, "commit", "-q", "-m", "fixture")
    commit = _git(root, "rev-parse", "HEAD")
    assert MODULE.run(
        ["manifest", "--root", str(root), "--source-commit", commit]
    ) == 0
    document = json.loads(capsys.readouterr().out)
    assert document["source_commit"] == commit
    assert document["workspace_source_manifest"]["files"] == 2
    assert len(document["workspace_source_manifest"]["sha256"]) == 64
    (root / "untracked").write_text("dirty\n")
    with pytest.raises(ValueError, match="clean"):
        MODULE.run(
            ["manifest", "--root", str(root), "--source-commit", commit]
        )


def test_candidate_output_is_exclusive(tmp_path: Path) -> None:
    output = tmp_path / "candidate.json"
    output.write_text("keep\n")
    with pytest.raises(FileExistsError):
        MODULE._canonical_output(output)
    assert output.read_text() == "keep\n"


def test_repository_coordinate_is_pinned() -> None:
    with pytest.raises(SystemExit):
        MODULE.parse_args(
            [
                "qualify",
                "--repository",
                "attacker/fork",
                "--cross-dataspace-artifact-id",
                "1",
                "--cross-lane-artifact-id",
                "2",
                "--source-commit",
                COMMIT,
                "--workspace-source-manifest-sha256",
                SOURCE_SHA256,
                "--reviewed-by",
                "reviewer",
                "--out",
                "candidate.json",
            ]
        )


def test_artifact_coordinate_is_bounded_to_signed_64_bit() -> None:
    with pytest.raises(SystemExit):
        MODULE.parse_args(
            [
                "qualify",
                "--repository",
                "hyperledger/iroha",
                "--cross-dataspace-artifact-id",
                str(1 << 63),
                "--cross-lane-artifact-id",
                "2",
                "--source-commit",
                COMMIT,
                "--workspace-source-manifest-sha256",
                SOURCE_SHA256,
                "--reviewed-by",
                "reviewer",
                "--out",
                "candidate.json",
            ]
        )


def test_archive_upper_bound_includes_all_metadata() -> None:
    names = [
        MODULE.MANIFEST_NAME,
        "Cargo.lock",
        "cargo-home/registry/cache/crate.crate",
    ]
    overhead = MODULE._stored_zip_upper_bound(0, names)
    payload = MODULE.MAX_BUNDLE_BYTES - overhead
    assert MODULE._stored_zip_upper_bound(payload, names) == MODULE.MAX_BUNDLE_BYTES
    assert (
        MODULE._stored_zip_upper_bound(payload + 1, names)
        == MODULE.MAX_BUNDLE_BYTES + 1
    )


def test_zip_directory_preflight_rejects_entry_count_before_parsing() -> None:
    end = MODULE.struct.pack(
        "<4s4H2LH",
        b"PK\x05\x06",
        0,
        0,
        2,
        2,
        1,
        0,
        0,
    )
    with pytest.raises(ValueError, match="central directory"):
        MODULE._preflight_zip_directory(
            io.BytesIO(b"x" + end),
            label="fixture ZIP",
            maximum_entries=1,
            maximum_directory_bytes=1024,
        )


@pytest.mark.parametrize(
    "mutation",
    ("flags", "comment", "extra", "external_attr"),
)
def test_zip_member_metadata_is_schema_closed(mutation: str) -> None:
    info = MODULE._zip_info("member", directory=False, size=1)
    info.compress_size = 1
    info.header_offset = 0
    if mutation == "flags":
        info.flag_bits = 0x1
    elif mutation == "comment":
        info.comment = b"comment"
    elif mutation == "extra":
        info.extra = b"\xfe\xca\x00\x00"
    else:
        info.external_attr |= 0o004 << 16
    with pytest.raises(ValueError, match="non-canonical|regular file"):
        MODULE._entry_kind(info)


@pytest.mark.parametrize(
    "name",
    (
        "toolchain//bin/rustc",
        "toolchain/./bin/rustc",
        "toolchain\\bin\\rustc",
        "toolchain/bin/rustc\0suffix",
    ),
)
def test_zip_member_paths_must_be_normalized(name: str) -> None:
    info = MODULE._zip_info(name, directory=False, size=1)
    with pytest.raises(ValueError, match="unsafe path"):
        MODULE._safe_member(info)


@pytest.mark.skipif(os.name == "nt", reason="hard-link fixture requires Unix")
def test_bundle_rejects_toolchain_hardlinks(tmp_path: Path) -> None:
    inputs = _inputs(tmp_path / "in")
    os.link(inputs[2] / "lib/runtime", inputs[2] / "lib/runtime-alias")
    with pytest.raises(ValueError, match="hard-linked file"):
        _build(tmp_path / "out", "cross-lane", inputs)


def test_windows_collisions_and_expanded_cargo_sources_are_rejected(
    tmp_path: Path,
) -> None:
    keys: set[str] = set()
    MODULE.corridor.register_windows_path(
        "toolchain/lib/straße", keys, label="fixture"
    )
    with pytest.raises(ValueError, match="Windows path collision"):
        MODULE.corridor.register_windows_path(
            "toolchain/lib/STRASSE", keys, label="fixture"
        )

    expanded_inputs = _inputs(tmp_path / "expanded")
    (expanded_inputs[1] / "registry/src").mkdir()
    with pytest.raises(ValueError, match="expanded source"):
        _build(tmp_path / "expanded-out", "cross-lane", expanded_inputs)


def test_archived_trees_require_explicit_directory_ancestors() -> None:
    records = [
        {
            "bytes": 1,
            "executable": True,
            "kind": "file",
            "path": "bin/rustc",
            "sha256": "0" * 64,
        }
    ]
    with pytest.raises(ValueError, match="omits directory bin"):
        MODULE._validate_explicit_tree(records, label="fixture tree")


def test_manifest_and_candidate_nested_keys_are_closed(tmp_path: Path) -> None:
    bundle = _build(
        tmp_path / "bundle", "cross-dataspace", _inputs(tmp_path / "in")
    )
    inspection = MODULE.inspect_bundle(bundle, suite="cross-dataspace")
    manifest = copy.deepcopy(inspection.manifest)
    manifest["schema_version"] = True
    with pytest.raises(ValueError, match="wrong contract"):
        MODULE._validate_manifest_shape(manifest, "cross-dataspace")

    candidate = MODULE.qualification_document(
        {
            "cross-dataspace": inspection,
            "cross-lane": MODULE.inspect_bundle(
                _build(tmp_path / "lane", "cross-lane", _inputs(tmp_path / "lane-in")),
                suite="cross-lane",
            ),
        },
        {"cross-dataspace": "1", "cross-lane": "2"},
        source_commit=COMMIT,
        workspace_source_manifest_sha256=SOURCE_SHA256,
        reviewed_by="reviewer",
    )
    candidate["suites"]["cross-lane"]["toolchain"]["tools"]["cargo"][
        "unexpected"
    ] = True
    with pytest.raises(ValueError, match="identity is ambiguous"):
        MODULE.validate_qualified_candidate(candidate)


def test_replaced_validated_temporary_cannot_be_published(tmp_path: Path) -> None:
    temporary = tmp_path / "candidate.tmp"
    output = tmp_path / "candidate.json"
    size, sha256, identity = MODULE._write_json_exclusive(
        temporary, {"qualification": "fixture"}
    )
    MODULE._read_bounded_payload(
        temporary,
        label="validated candidate",
        maximum=1024,
        expected_identity=identity,
    )
    temporary.unlink()
    temporary.write_text('{"qualification":"replacement"}\n')
    with pytest.raises(ValueError, match="temporary identity differs"):
        MODULE._publish_one(
            temporary,
            output,
            expected_bytes=size,
            expected_sha256=sha256,
            expected_identity=identity,
        )
    assert not output.exists()


def test_publication_rollback_never_deletes_output_replacement(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    temporary = tmp_path / "candidate.tmp"
    output = tmp_path / "candidate.json"
    size, sha256, identity = MODULE._write_json_exclusive(
        temporary, {"qualification": "fixture"}
    )
    real_link = os.link

    def link_then_replace(
        source: Path, destination: Path, *, follow_symlinks: bool
    ) -> None:
        real_link(source, destination, follow_symlinks=follow_symlinks)
        Path(destination).unlink()
        Path(destination).write_text("attacker replacement\n")

    monkeypatch.setattr(MODULE.os, "link", link_then_replace)
    with pytest.raises(ValueError, match="replacement temporary"):
        MODULE._publish_one(
            temporary,
            output,
            expected_bytes=size,
            expected_sha256=sha256,
            expected_identity=identity,
        )
    assert output.read_text() == "attacker replacement\n"


def test_publication_never_unlinks_replaced_temporary_during_cleanup(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    temporary = tmp_path / "candidate.tmp"
    output = tmp_path / "candidate.json"
    size, sha256, identity = MODULE._write_json_exclusive(
        temporary, {"qualification": "fixture"}
    )
    real_fsync = os.fsync
    replaced = False

    def replace_after_directory_sync(descriptor: int) -> None:
        nonlocal replaced
        real_fsync(descriptor)
        if not replaced:
            replaced = True
            temporary.unlink()
            temporary.write_text("attacker replacement\n")

    monkeypatch.setattr(MODULE.os, "fsync", replace_after_directory_sync)
    with pytest.raises(ValueError, match="changed before cleanup"):
        MODULE._publish_one(
            temporary,
            output,
            expected_bytes=size,
            expected_sha256=sha256,
            expected_identity=identity,
        )
    assert temporary.read_text() == "attacker replacement\n"
    assert not output.exists()


def test_materialization_failure_retains_private_tree(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle = _build(
        tmp_path / "bundle", "cross-lane", _inputs(tmp_path / "in")
    )
    destination = tmp_path / "materialized"

    def fail(*_args: object, **_kwargs: object) -> None:
        raise ValueError("forced closing verification failure")

    monkeypatch.setattr(MODULE, "verify_materialized_bundle", fail)
    with pytest.raises(ValueError, match="forced closing"):
        MODULE.materialize_bundle(bundle, destination, suite="cross-lane")
    assert destination.is_dir()


def test_cross_lane_filter_selects_exactly_two_nonignored_tests() -> None:
    source = (ROOT / "crates/iroha/src/client.rs").read_text(encoding="utf-8")
    matches = re.findall(
        r"(?m)(?P<attrs>(?:\s*#\[[^\]]+\]\s*)+)"
        r"fn (?P<name>get_sumeragi_status_rejects_[A-Za-z0-9_]+)\s*\(",
        source,
    )
    assert [name for _attrs, name in matches] == [
        "get_sumeragi_status_rejects_unknown_json_fields",
        "get_sumeragi_status_rejects_structurally_impossible_norito_and_json",
    ]
    assert all("#[test]" in attrs and "#[ignore]" not in attrs for attrs, _ in matches)
    assert "get_sumeragi_status_wire_rejects_" not in source
