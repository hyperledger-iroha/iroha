"""Exercise Rust source translation and fail-closed effect binding for upgrade activation."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_activation_rust")


def mutate(items, name, before, after):
    assert items[name].count(before) == 1
    return {**items, name: items[name].replace(before, after)}


@pytest.mark.parametrize(("name", "before", "after"), [
    ("support", "committee.iter().all(", "committee.iter().any("),
    ("counts", "height < self.valid_until", "height <= self.valid_until"),
    ("activate", "Missing(_)) => return true,", "Missing(_)) => return false,"),
    ("engine", "previous >= id", "previous > id"),
    ("check_attestation", "attestation.successor != change_set.successor", "attestation.successor != change_set.predecessor"),
])
def test_source_decision_changes_translation(gate, name, before, after):
    items = mutate(gate.read_items(), name, before, after)
    assert gate.generate(items) != gate.OUTPUT.read_text()


@pytest.mark.parametrize(("name", "before", "after"), [
    ("activate", "wtx.runtime_change_sets.insert(id, record);", ""),
    ("activate", "wtx.runtime_definitions.insert(definition, descriptor);", ""),
    ("activate", "support_refusal = Some(original);", "let _ = original;"),
    ("activate", "!super::catalog::sccp::retains_profiles", "super::catalog::sccp::retains_profiles"),
    ("activate", "!super::catalog::sccp::retains_profiles(&*wtx, &applied.selection)",
     "!super::catalog::sccp::retains_profiles(&*wtx, &current)"),
    ("activate", "!crate::smartcontracts::isi::sccp::risk::preserves_obligations",
     "crate::smartcontracts::isi::sccp::risk::preserves_obligations"),
    ("activate", "catalog::private_settlement_padding::check_transition", "other::check_transition"),
    ("activate", "soracloud_service_permission::check_transition", "other::check_transition"),
    ("activate", "sorafs_reliability::check_transition(&*wtx, &current, &applied.selection, now_ms)",
     "sorafs_reliability::check_transition(&*wtx, &current, &applied.selection, 0)"),
    ("activate", "Ok(index) => index,", "Ok(_) => std::collections::BTreeMap::new(),"),
    ("activate", "wtx.smart_contract_state.insert(key, value);", ""),
    ("engine", "selection.check_closure(&lookup)?;", ""),
    ("activate", "catalog::parliament_runtime_enactment::check_transition(&*wtx, &current, &applied.selection)",
     "catalog::parliament_runtime_enactment::check_transition(&*wtx, &current, &current)"),
    ("verify", ".verify(&self.attestation.validator, &payload)", ".verify(&self.attestation.validator, &[])"),
    ("digest", "members.dedup();", ""),
    ("record", "record.attestations[index] = signed", "record.attestations.insert(index, signed)"),
    ("submit", "record_attestation(&mut record, signed);", ""),
])
def test_missing_effect_fails_translation(gate, name, before, after):
    items = mutate(gate.read_items(), name, before, after)
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate(items)


def test_catalog_dependent_sccp_accounting_must_follow_release_support(gate):
    items = gate.read_items()
    body = items["activate"]
    start = body.index("if !crate::smartcontracts::isi::sccp::risk::preserves_obligations")
    guard = body[start:body.index("}", start) + 1]
    common = "let stranded = super::obligations::stranded("
    assert body.index(common) < body.index("ReleaseSupport::Supported") < start
    moved = body.replace(guard, "").replace(common, guard + "\n" + common)
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate({**items, "activate": moved})


def test_replication_index_must_be_published_only_after_acceptance(gate):
    items = gate.read_items()
    body = items["activate"]
    start = body.index("for (key, value) in replication_index {")
    end = body.index("}", start) + 1
    effect = body[start:end]
    branch = "let event = if let Some(applied) = applied {"
    assert body.index(branch) < start
    moved = body.replace(effect, "").replace(branch, effect + "\n" + branch)
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate({**items, "activate": moved})


def test_unrecognized_guard_fails(gate):
    with pytest.raises((KeyError, ValueError)):
        gate.guard("record.notice_elapsed(now_ms) || alternate_handler()")
