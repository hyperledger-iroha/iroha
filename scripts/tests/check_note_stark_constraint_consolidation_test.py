"""Mutation tests for the proof-managed-note constraint guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_note_stark_constraint_consolidation.py"
SPEC = importlib.util.spec_from_file_location("note_stark_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def _fixture(tmp_path: Path) -> Path:
    for relative in (guard.SHARED, *(profile[0] for profile in guard.PROFILES)):
        destination = tmp_path / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(REPO_ROOT / relative, destination)
        opening = guard._opening(REPO_ROOT, relative, [])
        assert opening is not None
        # The guard resolves the fixed opening revision, so replace Git only in
        # tests by monkeypatching _opening below rather than manufacturing a ref.
        (tmp_path / (str(relative) + ".opening")).write_text(opening)
    return tmp_path


def _check_fixture(root: Path, monkeypatch) -> list[str]:
    monkeypatch.setattr(
        guard,
        "_opening",
        lambda fixture_root, relative, findings: (
            fixture_root / (str(relative) + ".opening")
        ).read_text(),
    )
    return guard.check(root)


def test_live_consolidation_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_missing_profile_fails_closed(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path)
    (root / guard.PROFILES[0][0]).unlink()
    assert any("missing or non-regular" in finding for finding in _check_fixture(root, monkeypatch))


def test_shared_macro_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path)
    shared = root / guard.SHARED
    source = shared.read_text()
    marker = "macro_rules! define_note_profile_constraint_residues_v1"
    prefix, macro = source.split(marker, 1)
    shared.write_text(prefix + marker + macro.replace("value.mul(value.sub(F::ONE))", "F::ZERO", 1))
    findings = _check_fixture(root, monkeypatch)
    assert any("shared closing SHA-256 drifted" in finding for finding in findings)
    assert any("expanded current constraint body drifted" in finding for finding in findings)


def test_profile_offset_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path)
    profile = root / guard.PROFILES[1][0]
    profile.write_text(
        profile.read_text().replace(
            "distinct_right_bits_offset = SCRATCH_DISTINCT_RIGHT_BITS_OFFSET",
            "distinct_right_bits_offset = SCRATCH_VM_DIFFERENCE_BITS_OFFSET",
            1,
        )
    )
    assert any("closing identity drifted" in finding for finding in _check_fixture(root, monkeypatch))


def test_test_name_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path)
    profile = root / guard.PROFILES[0][0]
    profile.write_text(profile.read_text().replace("full_domain_stark_roundtrip", "renamed_roundtrip", 1))
    assert any("test name/attribute" in finding for finding in _check_fixture(root, monkeypatch))


def test_public_declaration_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path)
    shared = root / guard.SHARED
    shared.write_text(shared.read_text().replace("pub(crate) const NOTE_COPY", "const NOTE_COPY", 1))
    assert any("public declaration inventory drifted" in finding for finding in _check_fixture(root, monkeypatch))
