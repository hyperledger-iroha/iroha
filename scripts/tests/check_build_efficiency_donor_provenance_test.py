"""Focused tests for the frozen build-efficiency donor provenance guard."""

from __future__ import annotations

import copy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
from typing import Any

import pytest


MODULE_PATH = (
    Path(__file__).resolve().parents[1]
    / "check_build_efficiency_donor_provenance.py"
)
SPEC = importlib.util.spec_from_file_location(
    "check_build_efficiency_donor_provenance", MODULE_PATH
)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def git(root: Path, *arguments: str) -> str:
    """Run fixture Git without inheriting caller-controlled configuration."""

    environment = {
        key: value for key, value in os.environ.items() if not key.startswith("GIT_")
    }
    environment.update(
        {
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_OPTIONAL_LOCKS": "0",
        }
    )
    return subprocess.run(
        ["git", "-C", str(root), *arguments],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=environment,
    ).stdout.strip()


def write(path: Path, contents: str) -> None:
    """Create one UTF-8 fixture file and any missing parents."""

    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(contents, encoding="utf-8")


@pytest.fixture
def donor(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> tuple[Path, dict[str, Any]]:
    """Create a dirty donor with a descendant comparison commit."""

    root = tmp_path / "donor"
    root.mkdir()
    git(root, "init", "-q")
    git(root, "config", "user.name", "Provenance Test")
    git(root, "config", "user.email", "provenance@example.invalid")

    write(root / ".gitignore", "ignored.txt\n")
    write(root / "modified.txt", "before\n")
    write(root / "staged-deletion.txt", "staged\n")
    write(root / "unstaged-deletion.txt", "unstaged\n")
    write(root / "bin" / "tool.sh", "#!/bin/sh\nexit 0\n")
    (root / "bin" / "tool.sh").chmod(0o755)
    try:
        (root / "source-link").symlink_to("modified.txt")
    except OSError:
        pytest.skip("fixture filesystem does not support symbolic links")
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "donor head")
    donor_head = git(root, "rev-parse", "HEAD")

    git(root, "commit", "-q", "--allow-empty", "-m", "comparison descendant")
    comparison = git(root, "rev-parse", "HEAD")
    git(root, "checkout", "-q", "--detach", donor_head)

    write(root / "modified.txt", "after\n")
    (root / "staged-deletion.txt").unlink()
    git(root, "add", "-u", "--", "staged-deletion.txt")
    (root / "unstaged-deletion.txt").unlink()
    write(root / "untracked.txt", "untracked\n")
    write(root / "ignored.txt", "not selected\n")

    monkeypatch.setattr(MODULE, "EXPECTED_DONOR_HEAD", donor_head)
    monkeypatch.setattr(MODULE, "COMPARISON_COMMIT", comparison)
    monkeypatch.setattr(MODULE, "EXPECTED_MERGE_BASE", donor_head)
    monkeypatch.setattr(MODULE, "COMPARISON_IS_ANCESTOR_OF_DONOR_HEAD", False)
    monkeypatch.setattr(MODULE, "DONOR_HEAD_IS_ANCESTOR_OF_COMPARISON", True)

    manifest = MODULE.stable_live_manifest(root)
    return root, manifest


def reseal(manifest: dict[str, Any]) -> dict[str, Any]:
    """Recompute only the whole-document seal after a semantic mutation."""

    mutated = dict(manifest)
    mutated.pop("seal", None)
    return MODULE.add_self_seal(mutated)


def row_map(manifest: dict[str, Any]) -> dict[str, dict[str, Any]]:
    """Index compact fixture inventory rows by path."""

    return {row["path"]: row for row in manifest["inventory"]["rows"]}


def test_live_inventory_covers_deletions_modes_symlinks_and_untracked(
    donor: tuple[Path, dict[str, Any]],
) -> None:
    root, manifest = donor
    rows = row_map(manifest)

    assert rows["staged-deletion.txt"] == {
        "path": "staged-deletion.txt",
        "kind": "deleted",
        "executable": False,
        "bytes": 0,
        "sha256": MODULE.EMPTY_SHA256,
    }
    assert rows["unstaged-deletion.txt"]["kind"] == "deleted"
    assert rows["bin/tool.sh"]["executable"] is True
    assert rows["source-link"]["kind"] == "symlink"
    assert rows["untracked.txt"]["kind"] == "file"
    assert "ignored.txt" not in rows
    assert manifest["comparison"] == MODULE.expected_comparison()
    assert manifest["git_status"]["bytes"] > 0
    assert [row["path"] for row in manifest["inventory"]["rows"]] == sorted(
        rows, key=lambda path: path.encode("utf-8")
    )
    MODULE.validate_live_match(manifest, root)


def test_live_match_detects_content_mutation(
    donor: tuple[Path, dict[str, Any]],
) -> None:
    root, manifest = donor
    write(root / "modified.txt", "changed after sealing\n")

    with pytest.raises(MODULE.ProvenanceError, match="live donor does not match"):
        MODULE.validate_live_match(manifest, root)


def test_live_extracted_assets_detect_content_mutation(
    donor: tuple[Path, dict[str, Any]], monkeypatch: pytest.MonkeyPatch
) -> None:
    root, manifest = donor
    monkeypatch.setattr(MODULE, "LIVE_EXTRACTED_ASSET_PATHS", ("modified.txt",))
    MODULE.validate_live_extracted_assets(manifest, root)

    write(root / "modified.txt", "changed after extraction\n")
    with pytest.raises(
        MODULE.ProvenanceError, match="restored include asset does not match"
    ):
        MODULE.validate_live_extracted_assets(manifest, root)


def test_closed_git_configuration_cannot_hide_untracked_source(
    donor: tuple[Path, dict[str, Any]],
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    root, _manifest = donor
    hidden = root / "globally-hidden.txt"
    write(hidden, "must remain selected\n")
    excludes = tmp_path / "global-excludes"
    write(excludes, "globally-hidden.txt\n")
    hostile = tmp_path / "hostile.gitconfig"
    write(hostile, f"[core]\n\texcludesFile = {excludes}\n")
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", str(hostile))
    git(root, "config", "core.excludesFile", str(excludes))

    manifest = MODULE.stable_live_manifest(root)
    assert "globally-hidden.txt" in row_map(manifest)


@pytest.mark.parametrize(
    "mutation, message",
    [
        (
            lambda value: value["inventory"]["rows"].reverse(),
            "ascending UTF-8 byte order",
        ),
        (
            lambda value: value["inventory"]["rows"][0].__setitem__(
                "bytes", value["inventory"]["rows"][0]["bytes"] + 1
            ),
            "inventory.bytes",
        ),
        (
            lambda value: value["comparison"].__setitem__(
                "commit_is_ancestor_of_donor_head", True
            ),
            "d248 is not an ancestor",
        ),
        (
            lambda value: value["donor"].__setitem__("unexpected", "field"),
            "fields are not exact",
        ),
    ],
)
def test_self_validation_rejects_resealed_semantic_mutations(
    donor: tuple[Path, dict[str, Any]],
    mutation: Any,
    message: str,
) -> None:
    _root, manifest = donor
    mutated = copy.deepcopy(manifest)
    mutation(mutated)
    mutated = reseal(mutated)

    with pytest.raises(MODULE.ProvenanceError, match=message):
        MODULE.validate_manifest(mutated)


def test_self_seal_rejects_status_digest_mutation(
    donor: tuple[Path, dict[str, Any]],
) -> None:
    _root, manifest = donor
    mutated = copy.deepcopy(manifest)
    mutated["git_status"]["sha256"] = "0" * 64

    with pytest.raises(MODULE.ProvenanceError, match="seal.sha256"):
        MODULE.validate_manifest(mutated)


def test_manifest_file_requires_canonical_encoding_and_no_duplicate_fields(
    donor: tuple[Path, dict[str, Any]], tmp_path: Path
) -> None:
    _root, manifest = donor
    canonical = tmp_path / "canonical.json"
    MODULE.write_manifest(canonical, manifest)
    assert MODULE.load_manifest(canonical) == manifest

    noncanonical = tmp_path / "noncanonical.json"
    noncanonical.write_text(json.dumps(manifest), encoding="utf-8")
    with pytest.raises(MODULE.ProvenanceError, match="encoding is not canonical"):
        MODULE.load_manifest(noncanonical)

    duplicate = tmp_path / "duplicate.json"
    duplicate.write_text(
        '{"schema":"one","schema":"two"}\n', encoding="utf-8"
    )
    with pytest.raises(MODULE.ProvenanceError, match="duplicate field"):
        MODULE.load_manifest(duplicate)


def test_cli_write_requires_explicit_live_donor() -> None:
    with pytest.raises(MODULE.ProvenanceError, match="requires --donor-root"):
        MODULE.main(["--write-manifest"])
