"""Mutation tests for the Sumeragi v2 core test-consolidation guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_sumeragi_v2_core_test_consolidation.py"
SPEC = importlib.util.spec_from_file_location("v2_core_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def _fixture(tmp_path: Path, monkeypatch) -> Path:
    for relative in (guard.SOURCE, guard.CURRENT_ONLY_COMPANION):
        destination = tmp_path / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(REPO_ROOT / relative, destination)
    opening = guard._opening(REPO_ROOT, [])
    assert opening is not None
    monkeypatch.setattr(guard, "_opening", lambda root, findings: opening)
    return tmp_path


def test_live_consolidation_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_missing_companion_fails_closed(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    (root / guard.CURRENT_ONLY_COMPANION).unlink()
    assert any("missing or non-regular" in finding for finding in guard.check(root))


def test_companion_identity_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    companion = root / guard.CURRENT_ONLY_COMPANION
    companion.write_text(companion.read_text() + "\n")
    assert any(
        "current-only committee companion identity drifted" in finding
        for finding in guard.check(root)
    )


def test_source_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    source = root / guard.SOURCE
    source.write_text(source.read_text().replace("advance_current_body", "changed_body", 1))
    assert any("closing source identity drifted" in finding for finding in guard.check(root))


def test_test_name_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    source = root / guard.SOURCE
    source.write_text(source.read_text().replace("leader_rotation_reduces", "renamed_rotation", 1))
    assert any("test" in finding for finding in guard.check(root))


def test_helper_consumer_removal_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    source = root / guard.SOURCE
    text = source.read_text()
    helper = guard.HELPERS[0]
    prefix, definition, tail = text.partition(f"fn {helper}(")
    assert definition
    source.write_text(
        prefix + definition + tail.replace(f"{helper}(", "removed_helper(")
    )
    findings = guard.check(root)
    assert any("closing source identity drifted" in finding for finding in findings)
    assert any("no consumer" in finding for finding in findings)


def test_current_only_marker_removal_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    source = root / guard.SOURCE
    marker = guard.CURRENT_ONLY_MARKERS[0][0]
    source.write_text(source.read_text().replace(marker, "removed", 1))
    assert any("current-only marker drifted" in finding for finding in guard.check(root))
