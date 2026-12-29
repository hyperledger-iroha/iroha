"""Tail negative controls for the multilane model/source-binding contract."""

import shutil
from pathlib import Path
from typing import Optional

import pytest

from sumeragi_v2_multilane_models_test import (
    ROOT_DIR,
    canonical_contract,
    copy_layout_fixture,
    copy_stable_generation_diagnostics_fixture,
    load_checker,
    replace_once,
    replace_once_after,
    swap_ordered_once,
    swap_ordered_once_after,
    validate_fixture,
    validate_stable_generation_diagnostics_fixture,
)


def test_stable_generation_diagnostics_rejects_retry_bound_weakening(
    tmp_path: Path,
) -> None:
    module = load_checker()
    state, _helper = copy_stable_generation_diagnostics_fixture(tmp_path)
    replace_once(
        state,
        "const DIAGNOSTIC_STABLE_STATE_GENERATION_ATTEMPTS: usize = 4;",
        "const DIAGNOSTIC_STABLE_STATE_GENERATION_ATTEMPTS: usize = 40;",
    )
    errors = validate_stable_generation_diagnostics_fixture(tmp_path, module)
    assert any("four-attempt declaration" in error for error in errors), errors


def test_stable_generation_diagnostics_rejects_missing_fail_closed_sink(
    tmp_path: Path,
) -> None:
    module = load_checker()
    _state, helper = copy_stable_generation_diagnostics_fixture(tmp_path)
    replace_once(helper, "Err(generation_drift_error())", "derive()")
    errors = validate_stable_generation_diagnostics_fixture(tmp_path, module)
    assert any(
        "stable-generation diagnostics helper token" in error
        and "generation_drift_error" in error
        for error in errors
    ), errors


def test_inflight_composed_contract_rejects_tla_rehydrate_guard_omission(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = (
        tmp_path
        / "formal"
        / "sumeragi_v2"
        / "SumeragiV2InFlightFirstRelease.tla"
    )
    replace_once(
        path,
        "  /\\ p \\notin session.crashed\n"
        "  /\\ p \\in carrier.kuraActive\n"
        "  /\\ p \\notin session.bodies\n",
        "  /\\ p \\notin session.crashed\n"
        "  /\\ p \\notin session.bodies\n",
    )
    errors = validate_fixture(tmp_path, module, contract)
    assert any(
        "composed Rust/TLA action-alignment token" in error
        and "RehydrateLocalKuraCustody" in error
        for error in errors
    ), errors


def test_inflight_composed_contract_rejects_verus_rehydrate_tamper_proof_removal(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = (
        tmp_path
        / "crates/iroha_sumeragi_core/src/verus_proofs/in_flight_first_release_proofs.rs"
    )
    replace_once(
        path,
        "pub proof fn production_in_flight_first_release_local_kura_rehydration_rejects_volatile_drift(",
        "pub proof fn production_in_flight_first_release_local_kura_rehydration_allows_volatile_drift(",
    )
    errors = validate_fixture(tmp_path, module, contract)
    assert any(
        "production_in_flight_first_release_local_kura_rehydration_rejects_volatile_drift"
        in error
        for error in errors
    ), errors


def test_inflight_composed_contract_rejects_tla_snapshot_nonstutter_mapping(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = (
        tmp_path
        / "formal"
        / "sumeragi_v2"
        / "SumeragiV2InFlightFirstRelease.tla"
    )
    replace_once(
        path,
        "RecoverReservationSnapshot ==\n  UNCHANGED vars",
        "RecoverReservationSnapshot ==\n"
        "  /\\ queue' = [queue EXCEPT !.reservation = \"Live\"]\n"
        "  /\\ UNCHANGED <<ownership, payloadBinding, carrier, session, "
        "history, decision, release>>",
    )
    errors = validate_fixture(tmp_path, module, contract)
    assert any(
        "composed Rust/TLA action-alignment token" in error
        and "RecoverReservationSnapshot" in error
        for error in errors
    ), errors


def test_inflight_composed_contract_rejects_verus_snapshot_stutter_proof_removal(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = (
        tmp_path
        / "crates/iroha_sumeragi_core/src/verus_proofs/in_flight_first_release_proofs.rs"
    )
    replace_once(
        path,
        "pub proof fn production_in_flight_first_release_snapshot_recovery_is_stutter(",
        "pub proof fn production_in_flight_first_release_snapshot_recovery_is_unbound(",
    )
    errors = validate_fixture(tmp_path, module, contract)
    assert any(
        "production_in_flight_first_release_snapshot_recovery_is_stutter" in error
        for error in errors
    ), errors


def test_inflight_layout_contract_rejects_refinement_claim_inflation(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    module_path = (
        tmp_path
        / "formal"
        / "sumeragi_v2"
        / "SumeragiV2InFlightFirstRelease.tla"
    )
    replace_once(
        module_path,
        "InFlightFirstReleaseSpec == Init /\\ [][Next]_vars",
        "InFlightFirstReleaseProductionRefinementObligation == TRUE\n\n"
        "InFlightFirstReleaseSpec == Init /\\ [][Next]_vars",
    )
    errors = validate_fixture(tmp_path, module, contract)
    assert any("must not declare a production refinement" in error for error in errors)


def test_inflight_layout_contract_rejects_kura_release_prefix_preflight_weakening(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = tmp_path / "crates/iroha_core/src/kura.rs"
    replace_once(path, "if claim.stage > previous_stage", "if false")

    errors = validate_fixture(tmp_path, module, contract)

    assert any(
        "Kura::transition_autonomous_lane_entrypoint_claims_locked" in error
        and "if claim.stage > previous_stage" in error
        for error in errors
    ), errors


def test_inflight_layout_contract_rejects_kura_atomic_replace_order_drift(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = (
        tmp_path
        / "crates/iroha_core/src/kura/durable_block_and_atomic_sidecar_io.rs"
    )
    swap_ordered_once_after(
        path,
        "fn write_atomic_synced_impl_with_prefix(",
        ".write_all(bytes)",
        ".flush()",
    )

    errors = validate_fixture(tmp_path, module, contract)

    assert any(
        "ordered in-flight item write_atomic_synced_impl_with_prefix" in error
        and "missing or reorders token" in error
        for error in errors
    ), errors


def test_inflight_layout_contract_rejects_missing_queue_release_pending_guard(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = tmp_path / "crates/iroha_core/src/queue.rs"
    replace_once(
        path,
        "missing Queue release ownership cannot authorize pending Kura claims",
        "missing Queue release ownership is accepted without Kura evidence",
    )

    errors = validate_fixture(tmp_path, module, contract)

    assert any(
        "Queue::prepare_lane_reservation_release_barrier_inner" in error
        and "missing Queue release ownership cannot authorize pending Kura claims" in error
        for error in errors
    ), errors


def test_inflight_layout_contract_rejects_terminal_fifo_ownership_weakening(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = tmp_path / "crates/iroha_core/src/queue.rs"
    replace_once_after(
        path,
        "fn release_barrier_has_exact_fifo_ownership_locked(",
        "let Some(tx) = self.txs.get(&hash) else",
        "let Some(tx) = self.txs.iter().next() else",
    )

    errors = validate_fixture(tmp_path, module, contract)

    assert any(
        "Queue::release_barrier_has_exact_fifo_ownership_locked" in error
        and "let Some(tx) = self.txs.get(&hash) else" in error
        for error in errors
    ), errors


def test_inflight_layout_contract_rejects_expired_release_owner_filter(
    tmp_path: Path,
) -> None:
    module = load_checker()
    contract = canonical_contract()
    copy_layout_fixture(tmp_path, module, contract)
    path = tmp_path / "crates/iroha_core/src/queue.rs"
    replace_once(
        path,
        "            drop(tx);\n"
        "            if members.insert(hash)",
        "            if self.is_expired(tx.as_accepted()) {\n"
        "                continue;\n"
        "            }\n"
        "            drop(tx);\n"
        "            if members.insert(hash)",
    )

    errors = validate_fixture(tmp_path, module, contract)

    assert any(
        "Queue::fifo_with_released_reservations_locked" in error
        and "is_expired(" in error
        for error in errors
    ), errors


def test_logical_case_binding_is_exact_and_rejects_missing_or_duplicate_cases(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    module = load_checker()
    canonical = (
        'kura_logical_cases!(#[test] sync retained_case, "retained_case", '
        '"source.rs", "sync", "parent", "attr", "body", "assertions", '
        '1 => { let retained = true; assert!(retained); });\n'
    )

    def bind(source: str) -> tuple[Optional[str], list[str]]:
        monkeypatch.setattr(
            module,
            "_read_reviewed_rust_source",
            lambda *_args: (Path("source.rs"), source),
        )
        errors: list[str] = []
        item = module._rust_binding_item(
            ROOT_DIR,
            "source.rs",
            "logical_case",
            "retained_case",
            "logical-case fixture",
            errors,
        )
        return item, errors

    item, errors = bind(canonical)
    assert errors == []
    assert item is not None and "assert!(retained)" in item

    item, errors = bind(canonical + canonical)
    assert item is None
    assert any("found 2" in error for error in errors)

    item, errors = bind(canonical.replace("retained_case", "removed_case"))
    assert item is None
    assert any("found 0" in error for error in errors)


def copy_formal_workflow_fixture(tmp_path: Path, module) -> None:
    for relative in module.FORMAL_WORKFLOW_RELATIVES:
        destination = tmp_path / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT_DIR / relative, destination)


def formal_workflow_errors(
    tmp_path: Path, module, monkeypatch: pytest.MonkeyPatch
) -> tuple[str, ...]:
    monkeypatch.setattr(
        module,
        "_regular_file",
        lambda path, _label, _errors: path.is_file() and not path.is_symlink(),
    )
    errors: list[str] = []
    module._validate_apalache_gate(tmp_path, errors)
    return tuple(errors)


def test_formal_workflow_contract_rejects_missing_pr_preflight(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    module = load_checker()
    copy_formal_workflow_fixture(tmp_path, module)
    pr = tmp_path / ".github/workflows/pr.yml"
    replace_once(
        pr,
        "Validate pending authenticated Sumeragi formal inputs",
        "Validate weakened Sumeragi formal inputs",
    )
    errors = formal_workflow_errors(tmp_path, module, monkeypatch)
    assert any("preflight must occur exactly once" in error for error in errors)


def test_formal_workflow_contract_rejects_direct_pr_installers(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    module = load_checker()
    copy_formal_workflow_fixture(tmp_path, module)
    pr = tmp_path / ".github/workflows/pr.yml"
    nightly = tmp_path / ".github/workflows/nightly_sumeragi_formal.yml"
    source = nightly.read_text(encoding="utf-8")
    start = source.index("      - name: Install pinned formal tools\n")
    end = source.index("      - name:", start + 1)
    pr.write_text(
        pr.read_text(encoding="utf-8") + source[start:end],
        encoding="utf-8",
    )
    errors = formal_workflow_errors(tmp_path, module, monkeypatch)
    assert any("must not install or execute formal tools" in error for error in errors)


def test_formal_workflow_contract_rejects_missing_nightly_installer(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    module = load_checker()
    copy_formal_workflow_fixture(tmp_path, module)
    nightly = tmp_path / ".github/workflows/nightly_sumeragi_formal.yml"
    replace_once(
        nightly,
        "Install pinned formal tools",
        "Install incomplete formal tools",
    )
    errors = formal_workflow_errors(tmp_path, module, monkeypatch)
    assert any("installer exactly once" in error for error in errors)
