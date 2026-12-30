"""Tests for FASTPQ and AMX model coverage and reviewed Rust item checks."""

from __future__ import annotations

import importlib
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def contract(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_amx_contract")


def test_every_model_matches_reviewed_rust(contract):
    assert contract.reviewed_sources() == json.loads(contract.MANIFEST.read_text(encoding="utf-8"))


def test_relay_checks_pin_recovery_and_debit_policy(contract):
    """Removing both a Rust reference and its pin must not silently shrink coverage."""
    pins = json.loads(contract.MANIFEST.read_text(encoding="utf-8"))
    engine = "crates/iroha_payment/src/workflow/engine.rs::"
    for item in ("fn recovery_writes(", "fn next_sequence(", "fn commit(", "fn cancel_stored(",
                 "async fn advance_transaction(", "async fn dispatch_persisted("):
        assert engine + item in pins["Amx.RelayDelivery"]
    ledger = "crates/irohad/src/amx_relay/ledger.rs::"
    for item in ("fn identify(", "fn certified_expiry(", "fn verified_expiry(", "fn carrier_index(",
                 "fn certified_undispatched_expiry<'a>(", "fn check_signed("):
        assert ledger + item in pins["Amx.RelayDelivery"]
    custody = "crates/irohad/src/amx_relay/pending_custody.rs::"
    for module in ("Amx.RelayRestart", "Amx.RelayHistory"):
        assert custody + "pub(super) fn rebind_after_durable_expiry(" in pins[module]
    asset = "crates/iroha_core/src/smartcontracts/isi/asset.rs::"
    for item in ("fn ensure_user_numeric_asset_source_authority(", "fn ensure_not_private_fee_custody("):
        assert asset + item in pins["Fastpq.Security.TransferPolicy"]
    swap = "crates/iroha_core/src/executor/swap_output.rs::"
    for item in ("pub(super) fn eligible(", "fn qualify(", "fn resolve("):
        assert swap + item in pins["Fastpq.Security.ValidationFee"]


def test_relay_expiry_replay_covers_admissible_deadline(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    replay = importlib.import_module("amx_relay_replay")
    maximum = 2**64 - 1
    rows, ties = replay.expiry_vectors([0, 1, 2, maximum])
    assert len(set(rows)) == 4**3 * 2
    assert f"2 {maximum} 6 1 0 1" in rows
    assert ties == [
        (f"{height} {time} 6 {time} 0 0", "false", "true")
        for height in (2, maximum)
        for time in (0, 1, 2, maximum)
    ]
    assert "fn certified_expiry(" in replay.harness()


def test_reservation_replay_keeps_expired_identity_in_custody(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    replay = importlib.import_module("amx_reservation_replay")
    inputs = list(replay.cases())
    assert len(inputs) == 17268
    deferred = {case[-2] for case in inputs if case[0] == 2}
    assert deferred == set(range(6))
    assert "Progress::ExpiredCarrier" in replay.harness()


def test_mutation_and_reachability_checks(contract, monkeypatch, tmp_path, capsys):
    monkeypatch.setattr(contract, "LEAN", tmp_path)
    manifest = tmp_path / "pins.json"
    monkeypatch.setattr(contract, "MANIFEST", manifest)
    monkeypatch.setattr(importlib.import_module("isi_catalog"), "ROOT", tmp_path)
    (tmp_path / "Fastpq").mkdir()
    (tmp_path / "Fastpq.lean").write_text("import Fastpq.Fold\n", encoding="utf-8")
    (tmp_path / "Amx.lean").write_text("", encoding="utf-8")
    model = tmp_path / "Fastpq/Fold.lean"
    model.write_text("-- Rust: fold.rs::fn fold(\n", encoding="utf-8")
    source = tmp_path / "fold.rs"
    source.write_text("fn fold() { check() }\n", encoding="utf-8")
    monkeypatch.setattr(sys, "argv", ["contract", "--refresh"])
    assert contract.main() == 0
    reviewed = manifest.read_bytes()
    monkeypatch.setattr(sys, "argv", ["contract"])
    assert contract.main() == 0
    source.write_text("fn fold() { skip() }\n", encoding="utf-8")
    assert contract.main() == 1
    assert "Fastpq.Fold: Rust source changed" in capsys.readouterr().err
    assert manifest.read_bytes() == reviewed
    model.write_text("", encoding="utf-8")
    assert contract.main() == 1
    assert "missing Rust anchors" in capsys.readouterr().err
    (tmp_path / "Fastpq.lean").write_text("", encoding="utf-8")
    assert contract.main() == 1
    assert "unimported modules: Fastpq.Fold" in capsys.readouterr().err


def test_public_replay_reports_specific_coverage_and_value_gaps(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    replay = importlib.import_module("fastpq_public_replay")
    rows = ["public", "committed"] + [str(i) for i in range(512)]
    zero_cells = ["0"] * 49
    for case in range(2):
        rows.append(f"smt {case} accepted")
        rows.extend(" ".join([str(i)] + zero_cells) for i in range(704))
    rows.extend(f"smt {i} rejected" for i in range(2, 8))
    original = "\n".join(rows)
    replay.compare(original, original)
    with pytest.raises(ValueError, match="512 phases"):
        replay.compare(original, "\n".join(rows[:-1]))

    def check_mutation(index, value, message):
        changed = rows.copy()
        changed[index] = value
        with pytest.raises(ValueError, match=message):
            replay.compare(original, "\n".join(changed))

    check_mutation(410, "incorrect", "phase 408")
    first_row = rows.index("smt 0 accepted") + 1
    second_table = rows.index("smt 1 accepted") + 1
    check_mutation(first_row, "1 " + " ".join(zero_cells), "statement 0 row 0: address differs")
    check_mutation(first_row + 1, "1 0", "statement 0 row 1: expected an address and 49 cells")
    check_mutation(second_table, "0 " + " ".join(zero_cells[:-1] + ["1"]), "statement 1 address 0 column 48")
    check_mutation(-1, "smt 7 accepted", "SMT statement 7")


def test_native_public_schedule_matches_lean(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    importlib.import_module("fastpq_public_replay").main()


def test_native_hash_degrees_match_lean(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    importlib.import_module("fastpq_degree_replay").main()


def test_q77_challenges_and_verifier_calls(monkeypatch):
    """Check the reference transcript's 5,630 calls independently of the 5,993 ceiling."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    replay = importlib.import_module("fastpq_challenge_replay")
    replay.main()
    frozen = next(row for row in replay.cases() if row[0] == "frozen-10")
    tag, *indices = frozen[3].split()
    assert tag == "Queries" and len(indices) == 77
    # Each prefix in a tree names a distinct hash input, including the root.
    hashes = []
    for height in (23, 23, 19, 15, 12, 9, 7):
        leaves = {int(i) % (1 << height) for i in indices}
        hashes.append(sum(len({i >> depth for i in leaves}) for depth in range(height + 1)))
    assert hashes == [1387, 1387, 1078, 774, 518, 301, 163]
    assert sum(hashes) + 2 + 9 + 1 + 10 == 5630


def test_native_transforms_match_lean(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    importlib.import_module("fastpq_transform_replay").main()


def test_native_reservation_matches_lean(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    importlib.import_module("amx_reservation_replay").main()


def test_native_decision_history_matches_lean(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    importlib.import_module("amx_decision_replay").main()


def test_native_relay_search_matches_lean(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    importlib.import_module("amx_relay_replay").main()
