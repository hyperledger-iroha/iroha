"""Tests for the shared authenticated exact-source identity helper."""

from __future__ import annotations

import gc
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import weakref

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "authenticated_source_identity.py"
SPEC = importlib.util.spec_from_file_location("authenticated_source_identity", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


def _git(root: Path, *arguments: str) -> str:
    return subprocess.check_output(
        ["git", *arguments], cwd=root, text=True
    ).strip()


def _repository(tmp_path: Path) -> tuple[Path, str]:
    root = tmp_path / "source"
    root.mkdir()
    _git(root, "init", "-q")
    _git(root, "config", "user.name", "Source Identity Test")
    _git(root, "config", "user.email", "source-identity@example.invalid")
    (root / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crate"]\nresolver = "2"\n', encoding="utf-8"
    )
    crate = root / "crate"
    crate.mkdir()
    (crate / "Cargo.toml").write_text(
        '[package]\nname = "fixture"\nversion = "0.1.0"\nedition = "2024"\n',
        encoding="utf-8",
    )
    (crate / "lib.rs").write_text("pub fn fixture() {}\n", encoding="utf-8")
    _git(root, "add", ".")
    _git(root, "commit", "-q", "-m", "fixture")
    return root.resolve(), _git(root, "rev-parse", "HEAD")


def test_exact_clean_commit_emits_repeatable_full_source_identity(tmp_path: Path) -> None:
    root, commit = _repository(tmp_path)

    first = MODULE.source_identity_document(root, commit)
    second = MODULE.source_identity_document(root, commit)

    assert first == second
    assert set(first) == {"source_commit", "workspace_source_manifest"}
    assert first["source_commit"] == commit
    identity = first["workspace_source_manifest"]
    assert set(identity) == {"bytes", "deleted", "files", "sha256"}
    assert identity["files"] == 3
    assert identity["deleted"] == 0
    assert identity["bytes"] > 0
    assert len(identity["sha256"]) == 64

    result = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--root",
            str(root),
            "--source-commit",
            commit,
        ],
        cwd=root.parent,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 0
    assert json.loads(result.stdout) == first
    assert result.stdout.count("\n") == 1
    assert result.stderr == ""


@pytest.mark.parametrize("mutation", ("tracked", "untracked", "cargo-lock"))
def test_dirty_or_lock_bearing_source_is_rejected(
    tmp_path: Path, mutation: str
) -> None:
    root, commit = _repository(tmp_path)
    if mutation == "tracked":
        (root / "crate/lib.rs").write_text("pub fn changed() {}\n", encoding="utf-8")
    elif mutation == "untracked":
        (root / "extra.txt").write_text("untracked\n", encoding="utf-8")
    else:
        (root / "Cargo.lock").write_text("version = 4\n", encoding="utf-8")

    with pytest.raises(ValueError, match="exactly clean|Cargo.lock"):
        MODULE.source_identity_document(root, commit)


def test_ignored_root_cargo_lock_is_rejected(tmp_path: Path) -> None:
    root, _commit = _repository(tmp_path)
    (root / ".gitignore").write_text("Cargo.lock\n", encoding="utf-8")
    _git(root, "add", ".gitignore")
    _git(root, "commit", "-q", "-m", "ignore root lock")
    commit = _git(root, "rev-parse", "HEAD")
    lock = root / "Cargo.lock"
    lock.write_text("version = 4\n", encoding="utf-8")
    assert _git(root, "check-ignore", "Cargo.lock") == "Cargo.lock"

    with pytest.raises(ValueError, match="root must not contain Cargo.lock"):
        MODULE.source_identity_document(root, commit)


@pytest.mark.parametrize("retain_lock", (True, False))
def test_root_cargo_lock_race_is_rejected(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    retain_lock: bool,
) -> None:
    root, _commit = _repository(tmp_path)
    (root / ".gitignore").write_text("Cargo.lock\n", encoding="utf-8")
    _git(root, "add", ".gitignore")
    _git(root, "commit", "-q", "-m", "ignore root lock")
    commit = _git(root, "rev-parse", "HEAD")
    profile = MODULE._profile_module()
    original = profile.source_fingerprint
    raced = False

    def insert_ignored_lock(*args, **kwargs):  # noqa: ANN002, ANN003, ANN202
        nonlocal raced
        result = original(*args, **kwargs)
        if not raced:
            raced = True
            lock = root / "Cargo.lock"
            lock.write_text("version = 4\n", encoding="utf-8")
            if not retain_lock:
                lock.unlink()
        return result

    monkeypatch.setattr(profile, "source_fingerprint", insert_ignored_lock)
    monkeypatch.setattr(MODULE, "_profile_module", lambda: profile)
    with pytest.raises(ValueError, match="Cargo.lock"):
        MODULE.source_identity_document(root, commit)


def test_wrong_commit_and_noncanonical_root_are_rejected(tmp_path: Path) -> None:
    root, commit = _repository(tmp_path)
    with pytest.raises((ValueError, subprocess.CalledProcessError)):
        MODULE.source_identity_document(root, "f" * 40)
    link = tmp_path / "source-link"
    link.symlink_to(root, target_is_directory=True)
    with pytest.raises(ValueError, match="canonical non-symlink"):
        MODULE.source_identity_document(link, commit)


def test_mutation_between_repeated_captures_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root, commit = _repository(tmp_path)
    profile = MODULE._profile_module()
    original = profile.source_fingerprint
    calls = 0

    def mutate_after_first(*args, **kwargs):  # noqa: ANN002, ANN003, ANN202
        nonlocal calls
        result = original(*args, **kwargs)
        calls += 1
        if calls == 1:
            (root / "crate/lib.rs").write_text("pub fn raced() {}\n", encoding="utf-8")
        return result

    monkeypatch.setattr(profile, "source_fingerprint", mutate_after_first)
    monkeypatch.setattr(MODULE, "_profile_module", lambda: profile)
    with pytest.raises(ValueError, match="exactly clean"):
        MODULE.source_identity_document(root, commit)


def test_large_source_identity_never_uses_buffered_regular_reads(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root, _commit = _repository(tmp_path)
    large = root / "crate/large.bin"
    large.write_bytes(b"0123456789abcdef" * (128 * 1024) + b"x")
    _git(root, "add", "crate/large.bin")
    _git(root, "commit", "-q", "-m", "large source")
    commit = _git(root, "rev-parse", "HEAD")
    baseline = MODULE.source_identity_document(root, commit)
    profile = MODULE._profile_module()

    def forbid_buffered_read(*args, **kwargs):  # noqa: ANN002, ANN003, ANN202
        pytest.fail("authenticated source identity buffered a regular file")

    monkeypatch.setattr(profile, "_read_regular_stable_at", forbid_buffered_read)
    monkeypatch.setattr(MODULE, "_profile_module", lambda: profile)
    assert MODULE.source_identity_document(root, commit) == baseline

    with large.open("r+b") as stream:
        stream.seek(1024 * 1024)
        stream.write(b"!")
    with pytest.raises(ValueError, match="tracked bytes differ"):
        MODULE.source_identity_document(root, commit)


def test_git_inventory_limit_precedes_source_fingerprint(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root, commit = _repository(tmp_path)
    profile = MODULE._profile_module()
    monkeypatch.setattr(profile, "_MAX_TREE_RECORDS", 2)

    def forbid_fingerprint(*args, **kwargs):  # noqa: ANN002, ANN003, ANN202
        pytest.fail("source fingerprint ran after Git inventory overflow")

    monkeypatch.setattr(profile, "source_fingerprint", forbid_fingerprint)
    monkeypatch.setattr(MODULE, "_profile_module", lambda: profile)
    with pytest.raises(ValueError, match="inventory exceeds its record limit"):
        MODULE.source_identity_document(root, commit)


def test_first_capture_inventories_are_released_before_second(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root, commit = _repository(tmp_path)
    profile = MODULE._profile_module()
    real_require = profile.require_clean_source_at_commit
    real_gitlinks = profile.gitlinks_at_commit
    references: list[weakref.ReferenceType[object]] = []
    require_calls = 0

    class Paths(list):
        pass

    class Links(dict):
        pass

    def watched_require(*args, **kwargs):  # noqa: ANN002, ANN003, ANN202
        nonlocal require_calls
        if require_calls:
            gc.collect()
            assert references[0]() is None
            assert references[1]() is None
        paths = Paths(real_require(*args, **kwargs))
        references.append(weakref.ref(paths))
        require_calls += 1
        return paths

    def watched_gitlinks(*args, **kwargs):  # noqa: ANN002, ANN003, ANN202
        links = Links(real_gitlinks(*args, **kwargs))
        references.append(weakref.ref(links))
        return links

    monkeypatch.setattr(profile, "require_clean_source_at_commit", watched_require)
    monkeypatch.setattr(profile, "gitlinks_at_commit", watched_gitlinks)
    monkeypatch.setattr(MODULE, "_profile_module", lambda: profile)

    MODULE.source_identity_document(root, commit)
    gc.collect()
    assert require_calls == 2
    assert len(references) == 4
    assert all(reference() is None for reference in references)


def test_commit_spelling_is_closed_before_git_resolution(tmp_path: Path) -> None:
    root, _commit = _repository(tmp_path)
    with pytest.raises(ValueError, match="lowercase 40-character"):
        MODULE.source_identity_document(root, "HEAD")


def test_inert_gitlink_is_bound_to_its_commit_oid(tmp_path: Path) -> None:
    root, first_commit = _repository(tmp_path)
    _git(
        root,
        "update-index",
        "--add",
        "--cacheinfo",
        f"160000,{first_commit},inert-submodule",
    )
    _git(root, "commit", "-q", "-m", "add inert gitlink")
    (root / "inert-submodule").mkdir()
    commit = _git(root, "rev-parse", "HEAD")

    document = MODULE.source_identity_document(root, commit)

    assert document["workspace_source_manifest"]["files"] == 4
    assert document["workspace_source_manifest"]["deleted"] == 0


def test_hardlinked_source_file_is_rejected(tmp_path: Path) -> None:
    root, commit = _repository(tmp_path)
    os.link(root / "crate/lib.rs", tmp_path / "outside-hardlink")

    with pytest.raises(ValueError, match="hard-linked"):
        MODULE.source_identity_document(root, commit)
