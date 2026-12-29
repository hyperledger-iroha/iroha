"""Tests for deterministic Sumeragi formal-input bundle qualification."""

from __future__ import annotations

import ast
import copy
import hashlib
import importlib.util
import io
import json
import os
import subprocess
import sys
import zipfile
from pathlib import Path

import pytest


SCRIPT = (
    Path(__file__).resolve().parents[1]
    / "qualify_authenticated_sumeragi_formal_inputs.py"
)
SPEC = importlib.util.spec_from_file_location(
    "qualify_authenticated_sumeragi_formal_inputs", SCRIPT
)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.path.insert(0, str(SCRIPT.parent))
try:
    sys.modules[SPEC.name] = MODULE
    SPEC.loader.exec_module(MODULE)
finally:
    sys.path.pop(0)

ORIGINAL_PINS = copy.deepcopy(MODULE.TOOL_PINS)
UPLOADED_BUNDLES: dict[str, Path] = {}


@pytest.fixture(autouse=True)
def reset_pins_and_artifacts(monkeypatch: pytest.MonkeyPatch) -> None:
    """Keep fixture-only hashes and uploaded objects local to each test."""

    monkeypatch.setattr(MODULE, "TOOL_PINS", copy.deepcopy(ORIGINAL_PINS))
    UPLOADED_BUNDLES.clear()


def _write_executable(path: Path, payload: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(payload)
    path.chmod(0o700)


def formal_inputs(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> tuple[Path, Path, Path, Path]:
    """Create a tiny normalized payload matching the production topology."""

    tmp_path.mkdir(parents=True)
    lock = tmp_path / "Cargo.lock"
    lock.write_bytes(
        (SCRIPT.parents[1] / "scripts/formal/sumeragi_v2_harness.lock").read_bytes()
    )

    cargo_home = tmp_path / "cargo-home"
    (cargo_home / "git" / "db").mkdir(parents=True)
    (cargo_home / "registry" / "cache").mkdir(parents=True)
    (cargo_home / "git" / "db" / "pack").write_bytes(b"git-pack\n")
    (cargo_home / "registry" / "cache" / "crate").write_bytes(b"crate\n")

    tools = tmp_path / "formal-tools"
    _write_executable(tools / "java/temurin-17/bin/java", b"java\n")
    (tools / "java/temurin-17/release").write_text(
        'IMPLEMENTOR="Eclipse Adoptium"\nJAVA_VERSION="17.0.12+7"\n',
        encoding="utf-8",
    )

    pins = copy.deepcopy(ORIGINAL_PINS)
    tlapm = (
        tools
        / "tlapm"
        / str(pins["tlapm"]["commit"])
        / "x86_64-linux-gnu"
        / "tlapm/bin/tlapm"
    )
    _write_executable(tlapm, b"tlapm\n")
    (tlapm.parents[2] / "archive.sha256").write_text(
        f"{pins['tlapm']['archive_sha256']}\n", encoding="utf-8"
    )

    tla_jar = b"tla2tools fixture\n"
    tla_path = tools / "tla2tools" / str(pins["tla2tools"]["version"])
    tla_path.mkdir(parents=True)
    (tla_path / "tla2tools.jar").write_bytes(tla_jar)
    pins["tla2tools"]["jar_sha256"] = hashlib.sha256(tla_jar).hexdigest()

    apalache_launcher = b"#!/bin/sh\nexit 0\n"
    apalache_jar = b"apalache fixture\n"
    apalache = tools / "apalache" / f"v{pins['apalache']['version']}"
    _write_executable(apalache / "bin/apalache-mc", apalache_launcher)
    (apalache / "lib").mkdir(parents=True)
    (apalache / "lib/apalache.jar").write_bytes(apalache_jar)
    pins["apalache"]["launcher_sha256"] = hashlib.sha256(
        apalache_launcher
    ).hexdigest()
    pins["apalache"]["jar_sha256"] = hashlib.sha256(apalache_jar).hexdigest()
    (apalache / "archive.sha256").write_text(
        f"{pins['apalache']['archive_sha256']}\n", encoding="utf-8"
    )

    verus = (
        tools
        / "verus"
        / str(pins["verus"]["version"])
        / str(pins["verus"]["platform"])
    )
    _write_executable(verus / "verus", b"verus\n")
    _write_executable(verus / "cargo-verus", b"cargo-verus\n")
    (verus / "archive.sha256").write_text(
        f"{pins['verus']['archive_sha256']}\n", encoding="utf-8"
    )
    monkeypatch.setattr(MODULE, "TOOL_PINS", pins)

    rustup = tmp_path / "rustup-home"
    (rustup / "toolchains" / MODULE.TOOLCHAIN / "bin").mkdir(parents=True)
    (rustup / "settings.toml").write_text(
        f'version = "12"\ndefault_toolchain = "{MODULE.TOOLCHAIN}"\nprofile = "minimal"\n',
        encoding="utf-8",
    )
    for name in ("cargo", "rustc", "rustdoc"):
        _write_executable(
            rustup / "toolchains" / MODULE.TOOLCHAIN / "bin" / name,
            f"{name}\n".encode(),
        )
    return lock, cargo_home, tools, rustup


def bundle_args(
    inputs: tuple[Path, Path, Path, Path], output: Path
) -> list[str]:
    lock, cargo_home, tools, rustup = inputs
    return [
        "bundle",
        "--harness-lock",
        str(lock),
        "--cargo-home",
        str(cargo_home),
        "--formal-tools",
        str(tools),
        "--rustup-home",
        str(rustup),
        "--out",
        str(output),
    ]


def build_fixture_bundle(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> tuple[Path, MODULE.BundleInspection]:
    inputs = formal_inputs(tmp_path, monkeypatch)
    output_dir = tmp_path / "output"
    output_dir.mkdir()
    bundle = output_dir / MODULE.BUNDLE_NAME
    assert MODULE.run(bundle_args(inputs, bundle)) == 0
    return bundle, MODULE.inspect_bundle(bundle, working_directory=output_dir)


def install_artifact_download(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("IROHA_CI_ARTIFACT_TOKEN", "runtime-secret")

    def download(
        repository: str,
        artifact_id: str,
        token: str,
        maximum: int,
        destination: Path,
    ) -> Path:
        assert repository == "hyperledger/iroha"
        assert token == "runtime-secret"
        assert maximum == MODULE.MAX_BUNDLE_BYTES + MODULE.MAX_OUTER_OVERHEAD
        source = UPLOADED_BUNDLES.get(artifact_id)
        if source is None:
            raise ValueError("GitHub artifact request failed with HTTP 404")
        with zipfile.ZipFile(
            destination, "w", compression=zipfile.ZIP_STORED
        ) as archive:
            archive.writestr(MODULE.BUNDLE_NAME, source.read_bytes())
        return destination

    monkeypatch.setattr(MODULE.transport, "download_artifact", download)


def qualify_args(output: Path) -> list[str]:
    return [
        "qualify",
        "--repository",
        "hyperledger/iroha",
        "--artifact-id",
        "123",
        "--source-commit",
        "a" * 40,
        "--workspace-source-manifest-sha256",
        "b" * 64,
        "--reviewed-by",
        "independent-reviewer",
        "--out",
        str(output),
    ]


def git_repository(tmp_path: Path) -> tuple[Path, str]:
    """Create an exact source commit without Cargo or unsigned git commit."""

    root = tmp_path / "repo"
    (root / "member/src").mkdir(parents=True)
    (root / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["member"]\n', encoding="utf-8"
    )
    (root / "member/Cargo.toml").write_text(
        '[package]\nname = "member"\nversion = "0.1.0"\n', encoding="utf-8"
    )
    (root / "member/src/lib.rs").write_text("pub fn fixture() {}\n", encoding="utf-8")
    subprocess.run(["git", "init", "-q", str(root)], check=True)
    subprocess.run(
        ["git", "-C", str(root), "symbolic-ref", "HEAD", "refs/heads/main"],
        check=True,
    )
    subprocess.run(["git", "-C", str(root), "add", "--all"], check=True)
    tree = subprocess.check_output(
        ["git", "-C", str(root), "write-tree"], text=True
    ).strip()
    environment = os.environ.copy()
    environment.update(
        {
            "GIT_AUTHOR_DATE": "2000-01-01T00:00:00Z",
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
            "GIT_AUTHOR_NAME": "Fixture",
            "GIT_COMMITTER_DATE": "2000-01-01T00:00:00Z",
            "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
            "GIT_COMMITTER_NAME": "Fixture",
        }
    )
    commit = subprocess.check_output(
        ["git", "-C", str(root), "commit-tree", tree],
        input="fixture\n",
        text=True,
        env=environment,
    ).strip()
    subprocess.run(
        ["git", "-C", str(root), "update-ref", "refs/heads/main", commit],
        check=True,
    )
    return root, commit


def test_operator_imports_no_process_or_direct_network_api() -> None:
    tree = ast.parse(SCRIPT.read_text(encoding="utf-8"))
    imported = {
        alias.name
        for node in ast.walk(tree)
        if isinstance(node, (ast.Import, ast.ImportFrom))
        for alias in node.names
    }
    assert "subprocess" not in imported
    assert "urllib.request" not in imported


def test_manifest_emits_shared_full_clean_source_identity(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    root, commit = git_repository(tmp_path)
    expected = MODULE.source_identity.source_identity_document(root, commit)
    assert MODULE.run(
        ["manifest", "--root", str(root), "--source-commit", commit]
    ) == 0
    assert capsys.readouterr().out.encode() == (
        MODULE.corridor.canonical_json_bytes(expected) + b"\n"
    )
    assert expected["workspace_source_manifest"]["files"] == 3


@pytest.mark.parametrize("mutation", ("tracked", "untracked"))
def test_manifest_rejects_dirty_or_untracked_source(
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    mutation: str,
) -> None:
    root, commit = git_repository(tmp_path)
    if mutation == "tracked":
        (root / "member/src/lib.rs").write_text("pub fn changed() {}\n", encoding="utf-8")
    else:
        (root / "untracked.rs").write_text("fn untracked() {}\n", encoding="utf-8")
    with pytest.raises(ValueError, match="exactly clean"):
        MODULE.run(["manifest", "--root", str(root), "--source-commit", commit])
    assert capsys.readouterr().out == ""


def test_manifest_rejects_wrong_commit(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    root, _ = git_repository(tmp_path)
    with pytest.raises(ValueError, match="source commit mismatch"):
        MODULE.run(["manifest", "--root", str(root), "--source-commit", "0" * 40])
    assert capsys.readouterr().out == ""


def test_manifest_detects_source_race_between_captures(
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    root, commit = git_repository(tmp_path)
    profile = MODULE.source_identity._profile_module()
    real_fingerprint = profile.source_fingerprint
    calls = 0

    def mutate_after_first(*args: object, **kwargs: object) -> object:
        nonlocal calls
        result = real_fingerprint(*args, **kwargs)
        calls += 1
        if calls == 1:
            (root / "member/src/lib.rs").write_text(
                "pub fn raced() {}\n", encoding="utf-8"
            )
        return result

    monkeypatch.setattr(profile, "source_fingerprint", mutate_after_first)
    with pytest.raises(ValueError, match="exactly clean"):
        MODULE.run(["manifest", "--root", str(root), "--source-commit", commit])
    assert calls == 1
    assert capsys.readouterr().out == ""


def test_bundle_is_deterministic_and_inspection_matches_built_identities(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    inputs = formal_inputs(tmp_path / "inputs", monkeypatch)
    first_dir = tmp_path / "first"
    second_dir = tmp_path / "second"
    first_dir.mkdir()
    second_dir.mkdir()
    first = first_dir / MODULE.BUNDLE_NAME
    second = second_dir / MODULE.BUNDLE_NAME
    assert MODULE.run(bundle_args(inputs, first)) == 0
    assert MODULE.run(bundle_args(inputs, second)) == 0
    assert first.read_bytes() == second.read_bytes()

    first_identity = MODULE.inspect_bundle_identity(first)
    inspected = MODULE.inspect_bundle(first, working_directory=first_dir)
    assert inspected.bundle == first_identity
    assert inspected.cargo_cache.files == 2
    assert inspected.payload_tree.files >= 11
    assert inspected.payload_tree.bytes > 0
    with zipfile.ZipFile(first) as archive:
        names = [entry.filename.rstrip("/") for entry in archive.infolist()]
        assert names == sorted(names)
        assert archive.read("formal-workspace/Cargo.toml") == MODULE.formal.FORMAL_MANIFEST_BYTES
        assert hashlib.sha256(archive.read("formal-workspace/Cargo.lock")).hexdigest() == (
            MODULE.formal.HARNESS_LOCK_SHA256
        )

    materialized = tmp_path / "materialized"
    materialized.mkdir()
    materialized_inspection = MODULE.materialize_and_inspect_bundle(
        first, materialized
    )
    assert (materialized / "formal-workspace/Cargo.toml").is_file()
    assert materialized_inspection == inspected


def test_cache_identity_is_bound_by_bundle_and_candidate_sha(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    inputs = formal_inputs(tmp_path / "inputs", monkeypatch)
    first_dir = tmp_path / "first"
    second_dir = tmp_path / "second"
    first_dir.mkdir()
    second_dir.mkdir()
    first = first_dir / MODULE.BUNDLE_NAME
    second = second_dir / MODULE.BUNDLE_NAME
    assert MODULE.run(bundle_args(inputs, first)) == 0
    first_inspection = MODULE.inspect_bundle(first, working_directory=first_dir)

    (_, cargo_home, _, _) = inputs
    (cargo_home / "git/db/pack").write_bytes(b"git-pock\n")
    assert MODULE.run(bundle_args(inputs, second)) == 0
    second_inspection = MODULE.inspect_bundle(second, working_directory=second_dir)
    assert first_inspection.payload_tree == second_inspection.payload_tree
    assert first_inspection.cargo_cache.sha256 != second_inspection.cargo_cache.sha256
    assert first_inspection.bundle.size == second_inspection.bundle.size
    assert first_inspection.bundle.sha256 != second_inspection.bundle.sha256

    common = {
        "artifact_id": "123",
        "reviewed_by": "independent-reviewer",
        "source_commit": "a" * 40,
        "workspace_source_manifest_sha256": "b" * 64,
    }
    first_candidate = MODULE.qualification_document(
        inspection=first_inspection, **common
    )
    second_candidate = MODULE.qualification_document(
        inspection=second_inspection, **common
    )
    assert first_candidate["formal_tools"] == second_candidate["formal_tools"]
    assert first_candidate["input_bundle"] != second_candidate["input_bundle"]


def test_bundle_rejects_links_expanded_cache_and_wrong_pin(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    inputs = formal_inputs(tmp_path / "links", monkeypatch)
    lock, cargo_home, tools, rustup = inputs
    (tools / "java/temurin-17/alias").symlink_to("release")
    output_dir = tmp_path / "links-output"
    output_dir.mkdir()
    with pytest.raises(ValueError, match="link or reparse"):
        MODULE.run(bundle_args(inputs, output_dir / MODULE.BUNDLE_NAME))

    inputs = formal_inputs(tmp_path / "cache", monkeypatch)
    lock, cargo_home, tools, rustup = inputs
    (cargo_home / "git/checkouts").mkdir()
    output_dir = tmp_path / "cache-output"
    output_dir.mkdir()
    with pytest.raises(ValueError, match="expanded source"):
        MODULE.run(bundle_args(inputs, output_dir / MODULE.BUNDLE_NAME))

    inputs = formal_inputs(tmp_path / "pin", monkeypatch)
    lock, cargo_home, tools, rustup = inputs
    wrong_jar = (
        tools
        / "tla2tools"
        / str(MODULE.TOOL_PINS["tla2tools"]["version"])
        / "tla2tools.jar"
    )
    wrong_jar.write_bytes(b"wrong\n")
    output_dir = tmp_path / "pin-output"
    output_dir.mkdir()
    with pytest.raises(ValueError, match="repository pin"):
        MODULE.run(bundle_args(inputs, output_dir / MODULE.BUNDLE_NAME))

    inputs = formal_inputs(tmp_path / "marker", monkeypatch)
    lock, cargo_home, tools, rustup = inputs
    (tools / "apalache" / f"v{MODULE.TOOL_PINS['apalache']['version']}" / "archive.sha256").unlink()
    output_dir = tmp_path / "marker-output"
    output_dir.mkdir()
    with pytest.raises(ValueError, match="archive marker is required"):
        MODULE.run(bundle_args(inputs, output_dir / MODULE.BUNDLE_NAME))


def test_bundle_rejects_hardlink_and_non_pinned_rustup_selection(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    inputs = formal_inputs(tmp_path / "hardlink", monkeypatch)
    lock, cargo_home, tools, rustup = inputs
    original = tools / "java/temurin-17/release"
    os.link(original, tools / "java/temurin-17/release-copy")
    output_dir = tmp_path / "hardlink-output"
    output_dir.mkdir()
    with pytest.raises(ValueError, match="singly linked|hard-linked"):
        MODULE.run(bundle_args(inputs, output_dir / MODULE.BUNDLE_NAME))

    inputs = formal_inputs(tmp_path / "rustup", monkeypatch)
    lock, cargo_home, tools, rustup = inputs
    (rustup / "settings.toml").write_text(
        'version = "12"\ndefault_toolchain = "nightly"\n', encoding="utf-8"
    )
    output_dir = tmp_path / "rustup-output"
    output_dir.mkdir()
    with pytest.raises(ValueError, match="do not select"):
        MODULE.run(bundle_args(inputs, output_dir / MODULE.BUNDLE_NAME))


def test_bundle_detects_input_mutation_and_never_replaces_output(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    inputs = formal_inputs(tmp_path / "mutation", monkeypatch)
    lock, cargo_home, tools, rustup = inputs
    output_dir = tmp_path / "mutation-output"
    output_dir.mkdir()
    output = output_dir / MODULE.BUNDLE_NAME
    real_stream = MODULE._stream_item
    mutated = False

    def mutate_after_stream(item: MODULE.ArchiveItem, destination: object) -> tuple[int, str]:
        nonlocal mutated
        result = real_stream(item, destination)
        if not mutated and item.source is not None and not item.is_directory:
            mutated = True
            (cargo_home / "git/db/pack").write_bytes(b"changed\n")
        return result

    monkeypatch.setattr(MODULE, "_stream_item", mutate_after_stream)
    with pytest.raises(ValueError, match="changed"):
        MODULE.run(bundle_args(inputs, output))
    assert not output.exists()

    output.write_bytes(b"owner-data")
    with pytest.raises(FileExistsError, match="refusing to replace"):
        MODULE.run(bundle_args(inputs, output))
    assert output.read_bytes() == b"owner-data"


def test_bundle_rejects_metadata_overhead_before_creating_output(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    inputs = formal_inputs(tmp_path / "inputs", monkeypatch)
    lock_path, cargo_home, tools, rustup = inputs
    lock = MODULE._validate_lock(lock_path)
    cache, payload, _, _ = MODULE._inventories(cargo_home, tools, rustup)
    items = MODULE._archive_items(lock, cache, payload)
    raw_member_bytes = sum(item.size for item in items)
    monkeypatch.setattr(MODULE, "MAX_BUNDLE_BYTES", raw_member_bytes + 1)
    output_dir = tmp_path / "output"
    output_dir.mkdir()
    output = output_dir / MODULE.BUNDLE_NAME

    with pytest.raises(ValueError, match="stored-ZIP byte limit"):
        MODULE.run(bundle_args(inputs, output))

    assert not output.exists()
    assert list(output_dir.iterdir()) == []


def test_materialized_inspector_detects_pin_race(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, _ = build_fixture_bundle(tmp_path / "bundle", monkeypatch)
    materialized = tmp_path / "materialized"
    materialized.mkdir()
    MODULE.materialize_bundle(bundle, materialized)
    real_inventories = MODULE._inventories
    calls = 0

    def mutate_after_first(*args: object, **kwargs: object) -> object:
        nonlocal calls
        result = real_inventories(*args, **kwargs)
        calls += 1
        if calls == 1:
            jar = (
                materialized
                / "formal-tools/tla2tools"
                / str(MODULE.TOOL_PINS["tla2tools"]["version"])
                / "tla2tools.jar"
            )
            jar.write_bytes(b"raced\n")
        return result

    monkeypatch.setattr(MODULE, "_inventories", mutate_after_first)
    with pytest.raises(ValueError, match="repository pin"):
        MODULE.inspect_materialized_bundle(materialized)
    assert calls == 1


def test_inspector_never_removes_replacement_staging_path(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, _ = build_fixture_bundle(tmp_path / "bundle", monkeypatch)
    working = tmp_path / "working"
    working.mkdir()
    real_materialize = MODULE.materialize_and_inspect_bundle
    displaced: list[Path] = []

    def replace_after_inspection(path: Path, destination: Path) -> object:
        result = real_materialize(path, destination)
        moved = destination.with_name(destination.name + ".owned")
        destination.rename(moved)
        destination.mkdir()
        (destination / "replacement-sentinel").write_text("owner", encoding="utf-8")
        displaced.append(moved)
        return result

    monkeypatch.setattr(
        MODULE, "materialize_and_inspect_bundle", replace_after_inspection
    )
    with pytest.raises(ValueError, match="replaced; refusing cleanup"):
        MODULE.inspect_bundle(bundle, working_directory=working)
    replacements = list(working.glob("*/replacement-sentinel"))
    assert len(replacements) == 1
    assert replacements[0].read_text(encoding="utf-8") == "owner"
    assert len(displaced) == 1 and displaced[0].is_dir()


def test_member_validation_rejects_compression_case_collision_and_unsafe_path() -> None:
    keys: set[str] = set()
    directory = MODULE.ArchiveItem("formal-tools", True, False, 0)
    first = MODULE.ArchiveItem("formal-tools/Readme", False, False, 1)
    second = MODULE.ArchiveItem("formal-tools/README", False, False, 1)
    MODULE._safe_member(MODULE._zip_info(directory), keys)
    MODULE._safe_member(MODULE._zip_info(first), keys)
    with pytest.raises(ValueError, match="Windows path collision"):
        MODULE._safe_member(MODULE._zip_info(second), keys)

    compressed = MODULE._zip_info(first)
    compressed.compress_type = zipfile.ZIP_DEFLATED
    with pytest.raises(ValueError, match="unencrypted and stored"):
        MODULE._safe_member(compressed, set())

    ambiguous = MODULE._zip_info(first)
    ambiguous.orig_filename = f"{ambiguous.filename}\0ignored-suffix"
    with pytest.raises(ValueError, match="name is ambiguous"):
        MODULE._safe_member(ambiguous, set())

    unsafe = MODULE._zip_info(first)
    unsafe.filename = "formal-tools/../escape"
    unsafe.orig_filename = unsafe.filename
    with pytest.raises(ValueError, match="unsafe path"):
        MODULE._safe_member(unsafe, set())

    non_normal = MODULE._zip_info(first)
    non_normal.filename = "formal-tools//Readme"
    non_normal.orig_filename = non_normal.filename
    with pytest.raises(ValueError, match="lexically normalized"):
        MODULE._safe_member(non_normal, set())


def test_member_validation_requires_exact_canonical_metadata() -> None:
    item = MODULE.ArchiveItem("formal-tools/Readme", False, False, 1)
    unexpected_dos_attribute = MODULE._zip_info(item)
    unexpected_dos_attribute.external_attr |= 0x1
    with pytest.raises(ValueError, match="file mode is invalid"):
        MODULE._safe_member(unexpected_dos_attribute, set())

    directory = MODULE._zip_info(
        MODULE.ArchiveItem("formal-tools", True, False, 0)
    )
    directory.external_attr &= ~0x10
    with pytest.raises(ValueError, match="directory mode is invalid"):
        MODULE._safe_member(directory, set())

    unexpected_extra = MODULE._zip_info(item)
    unexpected_extra.extra = b"\xfe\xca\x00\x00"
    with pytest.raises(ValueError, match="central metadata is not canonical"):
        MODULE._safe_member(unexpected_extra, set())

    unexpected_version = MODULE._zip_info(item)
    unexpected_version.extract_version = 45
    with pytest.raises(ValueError, match="central metadata is not canonical"):
        MODULE._safe_member(unexpected_version, set())

    unexpected_utf8_flag = MODULE._zip_info(item)
    unexpected_utf8_flag.flag_bits = 0x800
    with pytest.raises(ValueError, match="unencrypted and stored"):
        MODULE._safe_member(unexpected_utf8_flag, set())

    nonempty_directory = MODULE._zip_info(
        MODULE.ArchiveItem("formal-tools", True, False, 0)
    )
    nonempty_directory.file_size = 1
    nonempty_directory.compress_size = 1
    with pytest.raises(ValueError, match="directory mode is invalid"):
        MODULE._safe_member(nonempty_directory, set())


def test_zip_directory_is_bounded_before_parsing_and_local_header_is_exact() -> None:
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

    archive_payload = io.BytesIO()
    item = MODULE.ArchiveItem("formal-workspace/Cargo.toml", False, False, 1)
    with zipfile.ZipFile(
        archive_payload, "w", compression=zipfile.ZIP_STORED
    ) as archive:
        archive.writestr(MODULE._zip_info(item), b"x")
    original = archive_payload.getvalue()
    with zipfile.ZipFile(io.BytesIO(original)) as archive:
        info = archive.infolist()[0]
    assert MODULE._validate_local_header(
        io.BytesIO(original), info, force_zip64=False
    ) == info.header_offset + zipfile.sizeFileHeader + len(info.filename) + 1
    mutated = bytearray(original)
    mutated[6] ^= 0x08
    with pytest.raises(ValueError, match="local header is non-canonical"):
        MODULE._validate_local_header(
            io.BytesIO(mutated), info, force_zip64=False
        )


def test_materializer_passes_held_bundle_descriptor_to_zipfile(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, _ = build_fixture_bundle(tmp_path / "bundle", monkeypatch)
    replacement = tmp_path / "replacement.zip"
    real_zipfile = MODULE.zipfile.ZipFile
    with real_zipfile(replacement, "w", compression=zipfile.ZIP_STORED) as archive:
        archive.writestr("wrong-root/file", b"unreviewed")
    sources: list[object] = []

    def redirect_path_source(source: object, *args: object, **kwargs: object) -> object:
        sources.append(source)
        if isinstance(source, (str, os.PathLike)):
            source = replacement
        return real_zipfile(source, *args, **kwargs)

    monkeypatch.setattr(MODULE.zipfile, "ZipFile", redirect_path_source)
    materialized = tmp_path / "materialized"
    materialized.mkdir()
    MODULE.materialize_bundle(bundle, materialized)

    assert sources and not isinstance(sources[0], (str, os.PathLike))
    assert (materialized / "formal-workspace/Cargo.toml").read_bytes() == (
        MODULE.formal.FORMAL_MANIFEST_BYTES
    )


def test_outer_artifact_name_is_unambiguous_and_extraction_holds_descriptor(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, inspection = build_fixture_bundle(tmp_path / "bundle", monkeypatch)
    ambiguous = zipfile.ZipInfo(MODULE.BUNDLE_NAME)
    ambiguous.orig_filename = f"{MODULE.BUNDLE_NAME}\0ignored-suffix"
    ambiguous.file_size = inspection.bundle.size
    with pytest.raises(ValueError, match="name is ambiguous"):
        MODULE._actions_bundle_entry([ambiguous])

    outer = tmp_path / "artifact.zip"
    replacement = tmp_path / "replacement-artifact.zip"
    real_zipfile = MODULE.zipfile.ZipFile
    with real_zipfile(outer, "w", compression=zipfile.ZIP_STORED) as archive:
        archive.writestr(MODULE.BUNDLE_NAME, bundle.read_bytes())
    with real_zipfile(replacement, "w", compression=zipfile.ZIP_STORED) as archive:
        archive.writestr("wrong.zip", b"unreviewed")
    sources: list[object] = []

    def redirect_path_source(source: object, *args: object, **kwargs: object) -> object:
        sources.append(source)
        if isinstance(source, (str, os.PathLike)):
            source = replacement
        return real_zipfile(source, *args, **kwargs)

    monkeypatch.setattr(MODULE.zipfile, "ZipFile", redirect_path_source)
    extracted = tmp_path / "extracted.zip"
    identity = MODULE._extract_actions_bundle(outer, extracted)

    assert sources and not isinstance(sources[0], (str, os.PathLike))
    assert identity.sha256 == inspection.bundle.sha256
    assert extracted.read_bytes() == bundle.read_bytes()


def test_publication_fsync_failure_rolls_back_and_allows_retry(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    temporary = tmp_path / ".candidate.tmp"
    output = tmp_path / "candidate.json"
    seal = MODULE._write_json_exclusive(temporary, {"candidate": "first"})
    real_fsync = MODULE.os.fsync

    def fail_fsync(descriptor: int) -> None:
        del descriptor
        raise OSError("injected directory fsync failure")

    monkeypatch.setattr(MODULE.os, "fsync", fail_fsync)
    with pytest.raises(OSError, match="injected directory fsync failure"):
        MODULE._publish_one(temporary, output, seal)
    assert not output.exists()
    assert not temporary.exists()

    monkeypatch.setattr(MODULE.os, "fsync", real_fsync)
    retry = tmp_path / ".candidate.retry"
    retry_seal = MODULE._write_json_exclusive(retry, {"candidate": "retry"})
    MODULE._publish_one(retry, output, retry_seal)
    assert json.loads(output.read_text(encoding="utf-8")) == {"candidate": "retry"}


def test_publication_refuses_replacement_after_validation(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    temporary = tmp_path / ".candidate.tmp"
    output = tmp_path / "candidate.json"
    seal = MODULE._write_json_exclusive(temporary, {"candidate": "reviewed"})
    real_link = MODULE.os.link

    def replace_during_link(
        source: Path,
        destination: Path,
        *,
        follow_symlinks: bool,
    ) -> None:
        source.unlink()
        source.write_text('{"candidate":"replacement"}\n', encoding="utf-8")
        real_link(source, destination, follow_symlinks=follow_symlinks)

    monkeypatch.setattr(MODULE.os, "link", replace_during_link)

    with pytest.raises(ValueError, match="did not bind the validated inode"):
        MODULE._publish_one(temporary, output, seal)

    assert output.read_text(encoding="utf-8") == '{"candidate":"replacement"}\n'
    assert temporary.read_text(encoding="utf-8") == '{"candidate":"replacement"}\n'


def test_publication_rollback_never_deletes_output_replacement(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    temporary = tmp_path / ".candidate.tmp"
    output = tmp_path / "candidate.json"
    seal = MODULE._write_json_exclusive(temporary, {"candidate": "reviewed"})
    real_link = MODULE.os.link

    def link_then_replace(
        source: Path, destination: Path, *, follow_symlinks: bool
    ) -> None:
        real_link(source, destination, follow_symlinks=follow_symlinks)
        destination.unlink()
        destination.write_text("attacker replacement\n", encoding="utf-8")

    monkeypatch.setattr(MODULE.os, "link", link_then_replace)
    with pytest.raises(ValueError, match="did not bind the validated inode"):
        MODULE._publish_one(temporary, output, seal)
    assert output.read_text(encoding="utf-8") == "attacker replacement\n"


def test_qualify_downloads_exact_numeric_artifact_and_writes_candidate(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, inspection = build_fixture_bundle(tmp_path / "bundle", monkeypatch)
    install_artifact_download(monkeypatch)
    UPLOADED_BUNDLES["123"] = bundle
    output = tmp_path / "candidate.json"
    assert MODULE.run(qualify_args(output)) == 0
    document = json.loads(output.read_text(encoding="utf-8"))
    assert document == MODULE.qualification_document(
        artifact_id="123",
        inspection=inspection,
        reviewed_by="independent-reviewer",
        source_commit="a" * 40,
        workspace_source_manifest_sha256="b" * 64,
    )
    assert document["input_bundle"]["artifact_id"] == 123
    assert document["qualification"] == "qualified"
    assert document["reason"] is None
    assert "runtime-secret" not in output.read_text(encoding="utf-8")
    assert "IROHA_CI_ARTIFACT_TOKEN" not in os.environ
    assert not list(tmp_path.glob(".*formal-inputs*.zip"))


def test_candidate_validator_closes_nested_source_bundle_and_tool_schema(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _bundle, inspection = build_fixture_bundle(tmp_path / "bundle", monkeypatch)
    document = MODULE.qualification_document(
        artifact_id="123",
        inspection=inspection,
        reviewed_by="independent-reviewer",
        source_commit="a" * 40,
        workspace_source_manifest_sha256="b" * 64,
    )
    MODULE._validate_candidate(document, inspection)

    mutation = copy.deepcopy(document)
    mutation["schema_version"] = True
    with pytest.raises(ValueError, match="status is invalid"):
        MODULE._validate_candidate(mutation, inspection)

    mutation = copy.deepcopy(document)
    mutation["required_source_commit"] = "A" * 40
    with pytest.raises(ValueError, match="source review is invalid"):
        MODULE._validate_candidate(mutation, inspection)

    mutation = copy.deepcopy(document)
    mutation["input_bundle"]["bytes"] += 1
    with pytest.raises(ValueError, match="does not bind the bundle"):
        MODULE._validate_candidate(mutation, inspection)

    mutation = copy.deepcopy(document)
    mutation["formal_tools"]["unexpected"] = True
    with pytest.raises(ValueError, match="tool schema is ambiguous"):
        MODULE._validate_candidate(mutation, inspection)

    mutation = copy.deepcopy(document)
    mutation["formal_tools"]["payload_tree"]["unexpected"] = True
    with pytest.raises(ValueError, match="payload schema is ambiguous"):
        MODULE._validate_candidate(mutation, inspection)


def test_qualify_rejects_missing_artifact_and_preserves_existing_output(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    install_artifact_download(monkeypatch)
    output = tmp_path / "candidate.json"
    with pytest.raises(ValueError, match="HTTP 404"):
        MODULE.run(qualify_args(output))
    assert not output.exists()
    assert "IROHA_CI_ARTIFACT_TOKEN" not in os.environ

    output.write_bytes(b"owner-data")
    with pytest.raises(FileExistsError, match="refusing to replace"):
        MODULE.run(qualify_args(output))
    assert output.read_bytes() == b"owner-data"


@pytest.mark.parametrize("artifact_id", ("0", "01", "-1", "1.0", "9223372036854775808"))
def test_qualify_requires_canonical_numeric_artifact_id(
    tmp_path: Path, artifact_id: str
) -> None:
    arguments = qualify_args(tmp_path / "candidate.json")
    arguments[arguments.index("123")] = artifact_id
    with pytest.raises(SystemExit):
        MODULE.parse_args(arguments)


def test_qualify_pins_artifact_repository(tmp_path: Path) -> None:
    arguments = qualify_args(tmp_path / "candidate.json")
    arguments[arguments.index("hyperledger/iroha")] = "someone/fork"
    with pytest.raises(SystemExit):
        MODULE.parse_args(arguments)


def test_qualify_has_no_local_bundle_bypass(tmp_path: Path) -> None:
    with pytest.raises(SystemExit):
        MODULE.parse_args([*qualify_args(tmp_path / "candidate.json"), "--bundle", "x.zip"])


def test_qualified_candidate_remains_rejected_by_pending_only_runner(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, _ = build_fixture_bundle(tmp_path / "bundle", monkeypatch)
    install_artifact_download(monkeypatch)
    UPLOADED_BUNDLES["123"] = bundle
    output = tmp_path / "candidate.json"
    assert MODULE.run(qualify_args(output)) == 0
    with pytest.raises(ValueError, match="qualified formal inputs are unsupported"):
        MODULE.formal.load_pending_qualification(output)


def test_actions_artifact_must_have_exact_single_member(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle, _ = build_fixture_bundle(tmp_path / "bundle", monkeypatch)
    monkeypatch.setenv("IROHA_CI_ARTIFACT_TOKEN", "runtime-secret")

    def wrong_download(
        repository: str,
        artifact_id: str,
        token: str,
        maximum: int,
        destination: Path,
    ) -> Path:
        del repository, artifact_id, token, maximum
        with zipfile.ZipFile(destination, "w") as archive:
            archive.writestr("wrong.zip", bundle.read_bytes())
        return destination

    monkeypatch.setattr(MODULE.transport, "download_artifact", wrong_download)
    output = tmp_path / "candidate.json"
    with pytest.raises(ValueError, match="exactly one"):
        MODULE.run(qualify_args(output))
    assert not output.exists()
