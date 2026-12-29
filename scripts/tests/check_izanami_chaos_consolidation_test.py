"""Mutation tests for the Izanami chaos-consolidation guard."""

from __future__ import annotations

import importlib.util
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_izanami_chaos_consolidation.py"
SPEC = importlib.util.spec_from_file_location("izanami_chaos_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def _fixture(tmp_path: Path, monkeypatch) -> Path:
    destination = tmp_path / guard.SOURCE
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_bytes((REPO_ROOT / guard.SOURCE).read_bytes())
    opening = guard._opening(REPO_ROOT, [])
    assert opening is not None
    monkeypatch.setattr(guard, "_opening", lambda root, findings: opening)
    return tmp_path


def _check_mutated(root: Path, monkeypatch, before: str, after: str) -> list[str]:
    source = root / guard.SOURCE
    payload = source.read_text()
    assert before in payload
    source.write_text(payload.replace(before, after, 1))
    monkeypatch.setattr(guard, "CLOSING_SHA256", guard._sha256(source.read_bytes()))
    monkeypatch.setattr(guard, "CLOSING_LINES", len(source.read_bytes().splitlines()))
    monkeypatch.setattr(
        guard,
        "REPLACEMENT_RUST_LINES",
        guard.GROSS_DELETION - (guard.OPENING_LINES - guard.CLOSING_LINES),
    )
    monkeypatch.setattr(
        guard, "NET_REDUCTION", guard.OPENING_LINES - guard.CLOSING_LINES
    )
    return guard.check(root)


def test_live_consolidation_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_missing_source_fails_closed(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    (root / guard.SOURCE).unlink()
    assert any("missing or non-regular" in finding for finding in guard.check(root))


def test_current_network_behavior_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _check_mutated(root, monkeypatch, "args.peers = 7;", "args.peers = 6;")
    assert any("current-only behavior marker drifted" in finding for finding in findings)


def test_test_attribute_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _check_mutated(root, monkeypatch, "#[test]\n", "#[ignore]\n")
    assert any("test name/attribute inventory drifted" in finding for finding in findings)


def test_assertion_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _check_mutated(root, monkeypatch, "assert_eq!(algorithm,", "assert_ne!(algorithm,")
    assert any("assertion inventory drifted" in finding for finding in findings)


def test_helper_consumer_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _check_mutated(
        root,
        monkeypatch,
        "fn endpoint_health_pool(endpoints: &[&str])",
        "fn endpoint_health_pool_removed(endpoints: &[&str])",
    )
    assert any("helper must have one definition" in finding for finding in findings)


def test_public_declaration_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _check_mutated(
        root, monkeypatch, "pub struct IzanamiRunner", "struct IzanamiRunner"
    )
    assert any("public declaration" in finding for finding in findings)
