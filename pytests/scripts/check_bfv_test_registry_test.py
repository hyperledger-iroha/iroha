"""Tests for the pinned BFV test-registry contract."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_bfv_test_registry.py"
SPEC = importlib.util.spec_from_file_location("check_bfv_test_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
REGISTRY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(REGISTRY)


def _copy_contract_files(destination: Path) -> None:
    contract_files = (
        REGISTRY.TEST_SOURCE,
        REGISTRY.CASE_FIXTURE,
        REGISTRY.TEST_INVENTORY,
        REGISTRY.LOGICAL_INVENTORY,
        *(evidence[0] for evidence in REGISTRY.DIAGNOSTIC_EVIDENCE),
    )
    for relative in contract_files:
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / relative, target)


def test_repository_registry_matches_pinned_contract() -> None:
    assert REGISTRY.check(ROOT) == []


def test_case_byte_or_order_drift_is_rejected(tmp_path: Path) -> None:
    _copy_contract_files(tmp_path)
    fixture = tmp_path / REGISTRY.CASE_FIXTURE
    data = fixture.read_bytes()
    fixture.write_bytes(data.replace(b"\n1\t", b"\n2\t", 1))

    findings = REGISTRY.check(tmp_path)

    assert "release-audit case SHA-256 changed" in findings
    assert "release-audit stable ID drift at row 1" in findings


def test_test_name_or_feature_gate_drift_is_rejected(tmp_path: Path) -> None:
    _copy_contract_files(tmp_path)
    source = tmp_path / REGISTRY.TEST_SOURCE
    text = source.read_text(encoding="utf-8")
    source.write_text(
        text.replace(
            "sync full_bootstrap_prover_input_digest_preflight_rejects_alias_matrix,",
            "sync renamed_full_bootstrap_prover_input_digest_preflight_rejects_alias_matrix,",
            1,
        ),
        encoding="utf-8",
    )

    findings = REGISTRY.check(tmp_path)

    assert (
        "Rust test names/order/gates/ignore flags differ from the pinned inventory" in findings
    )


def test_logical_case_body_or_assertion_drift_is_rejected(tmp_path: Path) -> None:
    _copy_contract_files(tmp_path)
    source = tmp_path / REGISTRY.TEST_SOURCE
    text = source.read_text(encoding="utf-8")
    source.write_text(
        text.replace(
            'Hash::new(b"prover-input-alias-matrix-trace-material-digest")',
            'Hash::new(b"prover-input-alias-matrix-mutated-digest")',
            1,
        ),
        encoding="utf-8",
    )

    findings = REGISTRY.check(tmp_path)

    assert "BFV logical-registry source SHA-256 changed" in findings
    assert any(
        finding.startswith("logical-case body digest drift:") for finding in findings
    )


def test_logical_inventory_byte_or_order_drift_is_rejected(tmp_path: Path) -> None:
    _copy_contract_files(tmp_path)
    inventory = tmp_path / REGISTRY.LOGICAL_INVENTORY
    data = inventory.read_bytes()
    inventory.write_bytes(data.replace(b"\n1\t", b"\n2\t", 1))

    findings = REGISTRY.check(tmp_path)

    assert "logical-case inventory SHA-256 changed" in findings
    assert "logical-case inventory ordinal drift at row 1" in findings


def test_duplicate_logical_inventory_consumer_is_rejected(tmp_path: Path) -> None:
    _copy_contract_files(tmp_path)
    source = tmp_path / REGISTRY.TEST_SOURCE
    text = source.read_text(encoding="utf-8")
    source.write_text(
        text.replace(
            'include_str!("fixtures/logical_case_inventory.v2.tsv")',
            '[include_str!("fixtures/logical_case_inventory.v2.tsv"), '
            'include_str!("fixtures/logical_case_inventory.v2.tsv")][0]',
            1,
        ),
        encoding="utf-8",
    )

    findings = REGISTRY.check(tmp_path)

    assert (
        "logical-case inventory must have exactly one Rust include_str! consumer"
        in findings
    )


def test_duplicate_registry_consumer_is_rejected(tmp_path: Path) -> None:
    _copy_contract_files(tmp_path)
    source = tmp_path / REGISTRY.TEST_SOURCE
    text = source.read_text(encoding="utf-8")
    source.write_text(
        text.replace(
            'include_str!("fixtures/release_audit_cases.v1.tsv")',
            '[include_str!("fixtures/release_audit_cases.v1.tsv"), '
            'include_str!("fixtures/release_audit_cases.v1.tsv")][0]',
            1,
        ),
        encoding="utf-8",
    )

    findings = REGISTRY.check(tmp_path)

    assert "release-audit asset must have exactly one Rust include_str! consumer" in findings


def test_current_only_diagnostic_evidence_drift_is_rejected(tmp_path: Path) -> None:
    _copy_contract_files(tmp_path)
    evidence = tmp_path / REGISTRY.DIAGNOSTIC_EVIDENCE[0][0]
    evidence.write_bytes(evidence.read_bytes() + b"\n")

    findings = REGISTRY.check(tmp_path)

    assert any(
        finding.startswith("diagnostic evidence byte length changed:")
        for finding in findings
    )
    assert any(
        finding.startswith("diagnostic evidence SHA-256 changed:")
        for finding in findings
    )
