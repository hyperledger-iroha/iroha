"""Mutation tests for the runtime-provider broker composite guard."""

from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_runtime_provider_broker_alias_consolidation.py"
LEDGER = REPO_ROOT / "ci/source_reduction_tranches.json"
SPEC = importlib.util.spec_from_file_location("broker_alias_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)
OPENING_BLOBS = {
    relative: guard._git_blob(REPO_ROOT, relative) for relative in guard.HEAD_SOURCES
}


def _copy(root: Path, relative: Path) -> None:
    destination = root / relative
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(REPO_ROOT / relative, destination)


def _fixture(tmp_path: Path, monkeypatch) -> Path:
    for relative in (*guard.SOURCES, guard.ASSET, guard.RELEASE_AUTOMATION):
        _copy(tmp_path, relative)
    monkeypatch.setattr(
        guard,
        "_git_blob",
        lambda _root, relative: OPENING_BLOBS[relative],
    )
    return tmp_path


def _refresh_source_identity(root: Path, monkeypatch, relative: Path) -> None:
    payload = (root / relative).read_bytes()
    sources = dict(guard.SOURCES)
    sources[relative] = (
        len(payload.splitlines()),
        len(payload),
        guard._sha256(payload),
    )
    monkeypatch.setattr(guard, "SOURCES", sources)
    manifest = [
        [str(path), lines, size, digest]
        for path, (lines, size, digest) in sources.items()
    ]
    monkeypatch.setattr(guard, "SOURCE_MANIFEST_SHA256", guard._json_sha(manifest))


def _mutate_source(
    root: Path,
    monkeypatch,
    relative: Path,
    before: str,
    after: str,
) -> list[str]:
    path = root / relative
    source = path.read_text()
    assert before in source
    path.write_text(source.replace(before, after, 1))
    _refresh_source_identity(root, monkeypatch, relative)
    return guard.check(root)


def test_live_composite_guard_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_missing_family_source_fails_closed(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    (root / Path("crates/irohad/src/runtime_provider_broker/api.rs")).unlink()
    findings = guard.check(root)
    assert any("missing or non-regular input" in finding for finding in findings)


def test_immutable_opening_identity_drift_is_rejected(
    tmp_path: Path, monkeypatch
) -> None:
    root = _fixture(tmp_path, monkeypatch)
    altered = dict(OPENING_BLOBS)
    altered[guard.SOURCE] += b"\n"
    monkeypatch.setattr(guard, "_git_blob", lambda _root, relative: altered[relative])
    findings = guard.check(root)
    assert any("immutable opening source identity drifted" in finding for finding in findings)


def test_slot_mapping_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        "const STREAM_TOKEN_SLOT: u16 = ProviderSlotV1::StreamTokenSigner.wire_id();",
        "const STREAM_TOKEN_SLOT: u16 = ProviderSlotV1::GatewayAcmeClient.wire_id();",
    )
    assert any("slot constant inventory drifted" in finding for finding in findings)
    assert any("residual token inventory drifted" in finding for finding in findings)


def test_type_alias_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        "type BillingStatement = sorafs_node::hedging_billing_service::SignedGovernedBillingStatementV1;",
        "type BillingStatement = sorafs_node::hedging_billing_service::BillingStatementAcknowledgementV1;",
    )
    assert any("type alias inventory drifted" in finding for finding in findings)
    assert any("residual token inventory drifted" in finding for finding in findings)


def test_alias_consumer_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        "MAX_POP_WRAPPED_DEK_BYTES_V1: usize = node_pop_api::POP_WRAPPED_DEK_MAX_BYTES_V1",
        "MAX_POP_WRAPPED_DEK_BYTES_V1: usize = node_pop_api::POP_ENCRYPTED_ENROLLMENT_MAX_BYTES_V1",
    )
    assert any("residual token inventory drifted" in finding for finding in findings)


def test_logical_attribute_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        "broker_logical_case!(#[test] broker_case_0001",
        "broker_logical_case!(#[ignore] broker_case_0001",
    )
    assert any("logical-case attribute digest drifted" in finding for finding in findings)


def test_logical_body_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        'expect("derive tiny fixed-headroom budget")',
        'expect("derive mutated fixed-headroom budget")',
    )
    assert any("logical-case body digest drifted" in finding for finding in findings)


def test_logical_assertion_digest_drift_is_rejected(
    tmp_path: Path, monkeypatch
) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        "13e2ba583b8bac100e61104018ae0c0693a5e7bfdaf0e8ee582389cf4066accf",
        "0" * 64,
    )
    assert any("logical-case assertion digest drifted" in finding for finding in findings)


def test_logical_stable_id_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        "broker_logical_case!(#[test] broker_case_0001",
        "broker_logical_case!(#[test] broker_case_9999",
    )
    assert any("typed broker stable-ID order drifted" in finding for finding in findings)
    assert any("checked inventory" in finding for finding in findings)


def test_external_wrapper_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    server_source = Path(
        "crates/irohad/src/runtime_provider_broker/server_source_tests.rs"
    )
    findings = _mutate_source(
        root,
        monkeypatch,
        server_source,
        "create hardlink regression directory",
        "create hardlink mutation directory",
    )
    assert any("literal external wrappers are not byte-identical" in finding for finding in findings)


def test_residual_production_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    production = Path(
        "crates/irohad/src/runtime_provider_broker/governance_request_ingress.rs"
    )
    findings = _mutate_source(
        root,
        monkeypatch,
        production,
        "governance_request_auth_scope_to_wire",
        "governance_request_auth_scope_to_wire_mutated",
    )
    assert any("residual token inventory drifted" in finding for finding in findings)


def test_source_fetch_session_network_binding_drift_is_rejected(
    tmp_path: Path, monkeypatch
) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        "archive.network_id != session_network_id",
        "archive.network_id == session_network_id",
    )
    assert any("residual token inventory drifted" in finding for finding in findings)


def test_macro_aggregate_binding_drift_is_rejected(
    tmp_path: Path, monkeypatch
) -> None:
    root = _fixture(tmp_path, monkeypatch)
    findings = _mutate_source(
        root,
        monkeypatch,
        guard.SOURCE,
        guard.INTERNAL_AGGREGATES["inventory"],
        "0" * 64,
    )
    assert any("logical-case source binding drifted" in finding for finding in findings)


def test_inventory_byte_identity_drift_is_rejected(
    tmp_path: Path, monkeypatch
) -> None:
    root = _fixture(tmp_path, monkeypatch)
    inventory = root / guard.ASSET
    inventory.write_bytes(inventory.read_bytes() + b"\n")
    findings = guard.check(root)
    assert any("inventory byte identity drifted" in finding for finding in findings)


def test_inventory_row_drift_is_rejected_after_identity_recalibration(
    tmp_path: Path, monkeypatch
) -> None:
    root = _fixture(tmp_path, monkeypatch)
    inventory = root / guard.ASSET
    payload = inventory.read_text()
    assert "decode_policies_are_explicit_and_cover_supported_operation_frames" in payload
    inventory.write_text(
        payload.replace(
            "decode_policies_are_explicit_and_cover_supported_operation_frames",
            "mutated_opening_name",
            1,
        )
    )
    mutated = inventory.read_bytes()
    monkeypatch.setattr(guard, "ASSET_BYTES", len(mutated))
    monkeypatch.setattr(guard, "ASSET_SHA256", guard._sha256(mutated))
    findings = guard.check(root)
    assert any("cases do not match the checked inventory" in finding for finding in findings)


def test_release_automation_selector_drift_is_rejected(
    tmp_path: Path, monkeypatch
) -> None:
    root = _fixture(tmp_path, monkeypatch)
    automation = root / guard.RELEASE_AUTOMATION
    payload = automation.read_text()
    wrapper = guard.RELEASE_AUTOMATION_WRAPPERS[0]
    assert wrapper in payload
    automation.write_text(payload.replace(wrapper, f"{wrapper}_mutated", 1))
    findings = guard.check(root)
    assert any("release-automation broker wrapper selectors drifted" in finding for finding in findings)


def test_exact_ledger_matches_composite_guard() -> None:
    ledger = json.loads(LEDGER.read_text())
    tranche = next(
        item
        for item in ledger["tranches"]
        if item["id"] == "runtime-provider-broker-alias-consolidation-v1"
    )
    assert tranche["opening_revision"] == guard.OPENING_REVISION
    assert tranche["opening_rust_lines"] == guard.HEAD_FAMILY_RUST_LINES
    assert tranche["closing_rust_lines"] == guard.CLOSING_FAMILY_RUST_LINES
    assert tranche["gross_deletion"] == guard.HEAD_GROSS_DELETION
    assert tranche["replacement_rust_lines"] == guard.HEAD_REPLACEMENT
    assert tranche["net_reduction"] == guard.HEAD_NET_REDUCTION
    assert tranche["logical_test_count"] == guard.LOGICAL_CASES
    assert tranche["assertion_count"] == guard.ASSERTION_COUNT
    assert tranche["source_manifest_sha256"] == guard.SOURCE_MANIFEST_SHA256
    assert tranche["logical_registry"]["inventory"] == {
        "bytes": guard.ASSET_BYTES,
        "path": str(guard.ASSET),
        "rows": guard.LOGICAL_CASES,
        "sha256": guard.ASSET_SHA256,
    }
    assert tranche["logical_registry"]["residual"] == {
        "tokens": guard.RESIDUAL_TOKENS,
        "sha256": guard.RESIDUAL_SHA256,
    }
