"""Tests for deterministic reviewed Cargo input qualification."""

from __future__ import annotations

import ast
import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

import pytest


SCRIPT = Path(__file__).resolve().parents[1] / "qualify_authenticated_cargo_inputs.py"
SPEC = importlib.util.spec_from_file_location("qualify_authenticated_cargo_inputs", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.path.insert(0, str(SCRIPT.parent))
try:
    sys.modules[SPEC.name] = MODULE
    SPEC.loader.exec_module(MODULE)
finally:
    sys.path.pop(0)

sys.path.insert(0, str(SCRIPT.parent))
try:
    PROFILE = MODULE._profile_module()
finally:
    sys.path.pop(0)

UNIX_SCRIPT = SCRIPT.parent / "run_authenticated_cargo.py"
UNIX_SPEC = importlib.util.spec_from_file_location(
    "qualifier_unix_authenticated_cargo", UNIX_SCRIPT
)
assert UNIX_SPEC is not None and UNIX_SPEC.loader is not None
UNIX = importlib.util.module_from_spec(UNIX_SPEC)
sys.modules[UNIX_SPEC.name] = UNIX
sys.path.insert(0, str(SCRIPT.parent))
try:
    UNIX_SPEC.loader.exec_module(UNIX)
finally:
    sys.path.pop(0)


LOCK = b'version = 4\n\n[[package]]\nname = "fixture"\nversion = "0.1.0"\n'
UPLOADED_BUNDLES: dict[str, Path] = {}


@pytest.fixture(autouse=True)
def actions_artifact_download(monkeypatch: pytest.MonkeyPatch) -> None:
    """Model an immutable artifact ID without permitting a local qualify input."""

    UPLOADED_BUNDLES.clear()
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
        assert maximum == MODULE.corridor.MAX_CACHE_BUNDLE_BYTES + MODULE.prepare.MAX_OUTER_OVERHEAD
        source = UPLOADED_BUNDLES.get(artifact_id)
        if source is None:
            raise ValueError("GitHub artifact request failed with HTTP 404")
        with zipfile.ZipFile(destination, "w", compression=zipfile.ZIP_STORED) as archive:
            archive.writestr(MODULE.prepare.BUNDLE_NAME, source.read_bytes())
        return destination

    monkeypatch.setattr(MODULE.prepare, "download_artifact", download)


def inputs(tmp_path: Path) -> tuple[Path, Path]:
    lock = tmp_path / "Cargo.lock"
    lock.write_bytes(LOCK)
    cargo_home = tmp_path / "cargo-home"
    (cargo_home / "git" / "db").mkdir(parents=True)
    (cargo_home / "registry" / "cache").mkdir(parents=True)
    (cargo_home / "git" / "db" / "pack").write_bytes(b"git pack\n")
    (cargo_home / "registry" / "cache" / "crate").write_bytes(b"crate bytes\n")
    return lock, cargo_home


def bundle_arguments(lock: Path, cargo_home: Path, bundle: Path) -> list[str]:
    return [
        "bundle",
        "--cargo-lock",
        str(lock),
        "--cargo-home",
        str(cargo_home),
        "--out",
        str(bundle),
    ]


def qualification_arguments(bundle: Path, qualification: Path) -> list[str]:
    UPLOADED_BUNDLES["123"] = bundle
    return [
        "qualify",
        "--repository",
        "hyperledger/iroha",
        "--manifest-tree-sha256",
        "a" * 64,
        "--artifact-id",
        "123",
        "--reviewed-by",
        "independent-reviewer",
        "--out",
        str(qualification),
    ]


def outer_zip(inner: bytes) -> bytes:
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_STORED) as archive:
        archive.writestr(MODULE.prepare.BUNDLE_NAME, inner)
    return output.getvalue()


def manifest_repository(tmp_path: Path, *, cargo_lock: bool = False) -> tuple[Path, str]:
    """Create one exact Git commit without asking Cargo or commit signing."""

    root = tmp_path / "repo"
    (root / "member").mkdir(parents=True)
    (root / "src").mkdir()
    (root / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["member"]\n', encoding="utf-8"
    )
    (root / "member" / "Cargo.toml").write_text(
        '[package]\nname = "member"\nversion = "0.1.0"\n', encoding="utf-8"
    )
    (root / "src" / "lib.rs").write_text("pub fn fixture() {}\n", encoding="utf-8")
    if cargo_lock:
        (root / "Cargo.lock").write_bytes(LOCK)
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


def manifest_arguments(root: Path, commit: str) -> list[str]:
    return [
        "manifest",
        "--root",
        str(root),
        "--source-commit",
        commit,
    ]


def test_operator_has_no_direct_subprocess_api() -> None:
    tree = ast.parse(SCRIPT.read_text(encoding="utf-8"))
    imported = {
        alias.name
        for node in ast.walk(tree)
        if isinstance(node, (ast.Import, ast.ImportFrom))
        for alias in node.names
    }
    assert "subprocess" not in imported


def test_manifest_derivation_emits_canonical_exact_commit_identity(
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    root, commit = manifest_repository(tmp_path)
    expected = PROFILE.cargo_manifest_tree_fingerprint(
        root, ["Cargo.toml", "member/Cargo.toml", "src/lib.rs"]
    )
    resolved_tools: list[str] = []
    real_resolve_tool = PROFILE.resolve_tool

    def resolve_only_git(name: str, *args: object, **kwargs: object) -> object:
        resolved_tools.append(name)
        return real_resolve_tool(name, *args, **kwargs)

    monkeypatch.setattr(PROFILE, "resolve_tool", resolve_only_git)

    assert MODULE.run(manifest_arguments(root, commit)) == 0

    document = {
        "manifest_tree": {
            "bytes": expected.bytes,
            "deleted": expected.deleted,
            "files": expected.files,
            "sha256": expected.sha256,
        },
        "source_commit": commit,
    }
    assert capsys.readouterr().out.encode("utf-8") == (
        MODULE.corridor.canonical_json_bytes(document) + b"\n"
    )
    assert resolved_tools == ["git"]


@pytest.mark.parametrize("mutation", ("tracked", "untracked"))
def test_manifest_derivation_rejects_dirty_or_untracked_source(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], mutation: str
) -> None:
    root, commit = manifest_repository(tmp_path)
    if mutation == "tracked":
        (root / "src" / "lib.rs").write_text("pub fn changed() {}\n", encoding="utf-8")
    else:
        (root / "untracked.rs").write_text("fn untracked() {}\n", encoding="utf-8")

    with pytest.raises(ValueError, match="exactly clean"):
        MODULE.run(manifest_arguments(root, commit))
    assert capsys.readouterr().out == ""


def test_manifest_derivation_rejects_wrong_commit_and_workspace_lock(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    root, commit = manifest_repository(tmp_path / "wrong")
    with pytest.raises(ValueError, match="source commit mismatch"):
        MODULE.run(manifest_arguments(root, "0" * 40))

    locked_root, locked_commit = manifest_repository(tmp_path / "locked", cargo_lock=True)
    with pytest.raises(ValueError, match="must not contain Cargo.lock"):
        MODULE.run(manifest_arguments(locked_root, locked_commit))
    assert commit != "0" * 40
    assert capsys.readouterr().out == ""


def test_manifest_derivation_rejects_symlink_root(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    root, commit = manifest_repository(tmp_path)
    alias = tmp_path / "repo-alias"
    alias.symlink_to(root, target_is_directory=True)

    with pytest.raises(ValueError, match="canonical non-symlink"):
        MODULE.run(manifest_arguments(alias, commit))
    assert capsys.readouterr().out == ""


def test_manifest_derivation_detects_mutation_between_clean_check_and_digest(
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    root, commit = manifest_repository(tmp_path)
    real_fingerprint = PROFILE.cargo_manifest_tree_fingerprint
    calls = 0

    def mutate_after_fingerprint(*args: object, **kwargs: object) -> object:
        nonlocal calls
        fingerprint = real_fingerprint(*args, **kwargs)
        calls += 1
        if calls == 1:
            (root / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
        return fingerprint

    monkeypatch.setattr(
        PROFILE, "cargo_manifest_tree_fingerprint", mutate_after_fingerprint
    )
    with pytest.raises(ValueError, match="exactly clean"):
        MODULE.run(manifest_arguments(root, commit))
    assert calls == 1
    assert capsys.readouterr().out == ""


def test_build_is_deterministic_and_runtime_materializable(tmp_path: Path) -> None:
    lock, cargo_home = inputs(tmp_path)
    first_dir = tmp_path / "first"
    second_dir = tmp_path / "second"
    first_dir.mkdir()
    second_dir.mkdir()
    first_bundle = first_dir / MODULE.prepare.BUNDLE_NAME
    first_qualification = first_dir / "qualification.json"
    second_bundle = second_dir / MODULE.prepare.BUNDLE_NAME
    second_qualification = second_dir / "qualification.json"

    assert MODULE.run(bundle_arguments(lock, cargo_home, first_bundle)) == 0
    assert MODULE.run(bundle_arguments(lock, cargo_home, second_bundle)) == 0
    assert first_bundle.read_bytes() == second_bundle.read_bytes()
    # Upload happens here in the real workflow. Qualification consumes the
    # existing member only after GitHub assigns the immutable artifact ID.
    assert MODULE.run(qualification_arguments(first_bundle, first_qualification)) == 0
    assert MODULE.run(qualification_arguments(second_bundle, second_qualification)) == 0
    assert first_qualification.read_bytes() == second_qualification.read_bytes()

    record = MODULE.corridor.load_qualification(first_qualification)
    unix_qualification = UNIX.load_qualification(first_qualification)
    assert (
        record.value.cargo_cache_bundle_bytes
        == unix_qualification.cargo_cache_bundle_bytes
    )
    assert (
        record.value.cargo_cache_bundle_sha256
        == unix_qualification.cargo_cache_bundle_sha256
    )
    assert MODULE.corridor.MAX_CACHE_BUNDLE_BYTES == UNIX.MAX_CACHE_BUNDLE_BYTES == 8 * 1024**3
    assert MODULE.corridor.MAX_CACHE_RECORDS == UNIX.MAX_CACHE_TREE_RECORDS == 250_000
    prepared = MODULE.prepare.prepare(
        record,
        tmp_path / "materialized",
        outer_zip(first_bundle.read_bytes()),
    )
    MODULE.prepare.verify_materialized(prepared, record.value)
    assert (prepared / "Cargo.lock").read_bytes() == LOCK
    windows_tree = MODULE.corridor.cargo_cache_tree_fingerprint(
        prepared / "cargo-home"
    )
    unix_tree = UNIX.profile.cargo_cache_tree_fingerprint(
        prepared / "cargo-home", reject_hardlinks=True
    )
    assert (
        windows_tree.sha256,
        windows_tree.records,
        windows_tree.files,
        windows_tree.bytes,
    ) == (
        unix_tree.sha256,
        unix_tree.records,
        unix_tree.files,
        unix_tree.bytes,
    )


def test_outputs_are_schema_closed_exclusive_and_singly_linked(tmp_path: Path) -> None:
    lock, cargo_home = inputs(tmp_path)
    bundle = tmp_path / MODULE.prepare.BUNDLE_NAME
    qualification = tmp_path / "qualified.json"
    bundle_args = bundle_arguments(lock, cargo_home, bundle)
    qualification_args = qualification_arguments(bundle, qualification)
    assert MODULE.run(bundle_args) == 0
    assert MODULE.run(qualification_args) == 0
    document = json.loads(qualification.read_text(encoding="utf-8"))
    assert set(document) == {
        "cargo_cache",
        "cargo_lock",
        "manifest_tree_sha256",
        "qualification",
        "required_rust_release",
        "review",
        "schema_version",
    }
    assert document["qualification"] == "qualified"
    assert document["review"] == {
        "artifact_id": "123",
        "reviewed_by": "independent-reviewer",
    }
    assert bundle.stat().st_nlink == 1
    assert qualification.stat().st_nlink == 1
    with pytest.raises(FileExistsError, match="refusing to replace"):
        MODULE.run(bundle_args)
    with pytest.raises(FileExistsError, match="refusing to replace"):
        MODULE.run(qualification_args)


def test_noncanonical_lock_and_nonportable_cache_fail_without_outputs(
    tmp_path: Path,
) -> None:
    lock, cargo_home = inputs(tmp_path)
    bundle = tmp_path / MODULE.prepare.BUNDLE_NAME
    qualification = tmp_path / "qualified.json"
    lock.write_bytes(LOCK.replace(b"version = 4", b"version = 3"))
    with pytest.raises(ValueError, match="Cargo v4"):
        MODULE.run(bundle_arguments(lock, cargo_home, bundle))
    assert not bundle.exists()
    assert not qualification.exists()

    lock.write_bytes(LOCK)
    (cargo_home / "registry" / "CON").write_bytes(b"reserved")
    with pytest.raises(ValueError, match="Windows-safe|reserved"):
        MODULE.run(bundle_arguments(lock, cargo_home, bundle))
    assert not bundle.exists()
    assert not qualification.exists()


def test_hardlinked_cache_input_is_normalized_by_the_bundle(tmp_path: Path) -> None:
    lock, cargo_home = inputs(tmp_path)
    source = cargo_home / "git" / "db" / "pack"
    os.link(source, cargo_home / "git" / "db" / "pack-copy")
    bundle = tmp_path / MODULE.prepare.BUNDLE_NAME
    assert MODULE.run(bundle_arguments(lock, cargo_home, bundle)) == 0
    qualification = tmp_path / "qualified.json"
    assert MODULE.run(qualification_arguments(bundle, qualification)) == 0
    record = MODULE.corridor.load_qualification(qualification)
    prepared = MODULE.prepare.prepare(
        record,
        tmp_path / "materialized-hardlinks",
        outer_zip(bundle.read_bytes()),
    )
    first = prepared / "cargo-home" / "git" / "db" / "pack"
    second = prepared / "cargo-home" / "git" / "db" / "pack-copy"
    assert first.read_bytes() == second.read_bytes()
    assert first.stat().st_nlink == second.stat().st_nlink == 1


def test_executable_cache_input_is_rejected_by_every_runtime_fingerprint(
    tmp_path: Path,
) -> None:
    lock, cargo_home = inputs(tmp_path)
    executable = cargo_home / "registry" / "cache" / "crate"
    executable.chmod(0o700)
    bundle = tmp_path / MODULE.prepare.BUNDLE_NAME
    with pytest.raises(ValueError, match="must not be executable"):
        MODULE.run(bundle_arguments(lock, cargo_home, bundle))
    with pytest.raises(ValueError, match="executable file"):
        MODULE.corridor.cargo_cache_tree_fingerprint(cargo_home)
    with pytest.raises(ValueError, match="executable file"):
        UNIX.profile.cargo_cache_tree_fingerprint(cargo_home)
    assert not bundle.exists()


def test_existing_bundle_with_unicode_normalization_collision_cannot_be_qualified(
    tmp_path: Path,
) -> None:
    bundle = tmp_path / MODULE.prepare.BUNDLE_NAME
    composed = "cargo-home/registry/cache/caf\N{LATIN SMALL LETTER E WITH ACUTE}"
    decomposed = "cargo-home/registry/cache/cafe\N{COMBINING ACUTE ACCENT}"
    with zipfile.ZipFile(bundle, "w", compression=zipfile.ZIP_STORED) as archive:
        archive.writestr("Cargo.lock", LOCK)
        archive.writestr("cargo-home/git/db/pack", b"git pack\n")
        archive.writestr(composed, b"first")
        archive.writestr(decomposed, b"second")
    qualification = tmp_path / "qualified.json"
    with pytest.raises(ValueError, match="Windows path collision"):
        MODULE.run(qualification_arguments(bundle, qualification))
    assert not qualification.exists()


def test_runtime_collision_key_matches_qualifier_unicode_semantics() -> None:
    keys: set[str] = set()
    MODULE.corridor.register_windows_path(
        "registry/cache/caf\N{LATIN SMALL LETTER E WITH ACUTE}",
        keys,
        label="authenticated Cargo cache",
    )
    with pytest.raises(ValueError, match="Windows path collision"):
        MODULE.corridor.register_windows_path(
            "registry/cache/cafe\N{COMBINING ACUTE ACCENT}",
            keys,
            label="authenticated Cargo cache",
        )


def test_second_pass_needs_only_uploaded_member_and_real_artifact_id(
    tmp_path: Path,
) -> None:
    lock, cargo_home = inputs(tmp_path)
    bundle = tmp_path / MODULE.prepare.BUNDLE_NAME
    assert MODULE.run(bundle_arguments(lock, cargo_home, bundle)) == 0
    lock.unlink()
    shutil.rmtree(cargo_home)

    qualification = tmp_path / "qualified.json"
    assert MODULE.run(qualification_arguments(bundle, qualification)) == 0
    document = json.loads(qualification.read_text(encoding="utf-8"))
    assert document["review"]["artifact_id"] == "123"


def test_qualification_downloads_exact_artifact_and_rejects_missing_or_extra_members(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    lock, cargo_home = inputs(tmp_path)
    bundle = tmp_path / MODULE.prepare.BUNDLE_NAME
    assert MODULE.run(bundle_arguments(lock, cargo_home, bundle)) == 0
    qualification = tmp_path / "qualified.json"

    arguments = qualification_arguments(bundle, qualification)
    arguments[arguments.index("123")] = "999"
    with pytest.raises(ValueError, match="HTTP 404"):
        MODULE.run(arguments)
    assert not qualification.exists()

    def unrelated(
        _repository: str,
        _artifact_id: str,
        _token: str,
        _maximum: int,
        destination: Path,
    ) -> Path:
        with zipfile.ZipFile(destination, "w") as archive:
            archive.writestr("unrelated.zip", bundle.read_bytes())
        return destination

    monkeypatch.setattr(MODULE.prepare, "download_artifact", unrelated)
    with pytest.raises(ValueError, match="exactly one"):
        MODULE.run(qualification_arguments(bundle, qualification))
    assert not qualification.exists()


def test_qualification_cli_has_no_local_bundle_input() -> None:
    with pytest.raises(SystemExit):
        MODULE.parse_args(
            [
                "qualify",
                "--bundle",
                MODULE.prepare.BUNDLE_NAME,
                "--repository",
                "hyperledger/iroha",
                "--manifest-tree-sha256",
                "a" * 64,
                "--artifact-id",
                "123",
                "--reviewed-by",
                "reviewer",
                "--out",
                "qualification.json",
            ]
        )


@pytest.mark.parametrize(
    ("section", "field", "value"),
    (
        ("bundle", "bytes", 8 * 1024**3 + 1),
        ("tree", "bytes", 64 * 1024**3 + 1),
        ("tree", "records", 250_001),
    ),
)
def test_qualification_limits_match_unix_and_windows_loaders(
    tmp_path: Path, section: str, field: str, value: int
) -> None:
    lock, cargo_home = inputs(tmp_path)
    bundle = tmp_path / MODULE.prepare.BUNDLE_NAME
    qualification = tmp_path / "qualified.json"
    assert MODULE.run(bundle_arguments(lock, cargo_home, bundle)) == 0
    assert MODULE.run(qualification_arguments(bundle, qualification)) == 0
    payload = json.loads(qualification.read_text(encoding="utf-8"))
    payload["cargo_cache"][section][field] = value
    mutated = tmp_path / f"{section}-{field}.json"
    mutated.write_text(json.dumps(payload), encoding="utf-8")

    with pytest.raises(ValueError, match="exceeds|invalid"):
        MODULE.corridor.load_qualification(mutated)
    with pytest.raises(ValueError, match="exceeds|positive"):
        UNIX.load_qualification(mutated)


def test_cache_roots_must_be_directories_for_both_runtime_fingerprints(
    tmp_path: Path,
) -> None:
    cache = tmp_path / "cargo-home"
    cache.mkdir()
    (cache / "git").write_bytes(b"not a directory")
    (cache / "registry").write_bytes(b"not a directory")
    with pytest.raises(ValueError, match="roots must be directories"):
        MODULE._cache_root(cache)


@pytest.mark.parametrize("expanded", ("git/checkouts/dependency", "registry/src/crate"))
def test_operator_rejects_expanded_dependency_source(
    tmp_path: Path, expanded: str
) -> None:
    cache = tmp_path / "cache"
    (cache / "git" / "db").mkdir(parents=True)
    (cache / "registry" / "cache").mkdir(parents=True)
    (cache / "git" / "db" / "pack").write_bytes(b"git-db")
    (cache / "registry" / "cache" / "crate").write_bytes(b"crate-archive")
    target = cache / expanded
    target.mkdir(parents=True)
    (target / "build.rs").write_text("fn main() {}\n", encoding="utf-8")
    with pytest.raises(ValueError, match="expanded source is forbidden"):
        MODULE.cache_inventory(MODULE._cache_root(cache))
    with pytest.raises(ValueError, match="expanded source is forbidden"):
        MODULE.corridor.cargo_cache_tree_fingerprint(cache)
    with pytest.raises(ValueError, match="expanded source is forbidden"):
        UNIX.profile.cargo_cache_tree_fingerprint(cache)
