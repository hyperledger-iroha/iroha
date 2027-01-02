"""Exercise Rust source translation and fail-closed effect binding for upgrade activation."""

import importlib
from pathlib import Path
import subprocess

import pytest

SPONSORSHIP_CHECK = (
    "catalog::private_sponsorship::check_governed_transition("
    "&*wtx, &current, &applied.selection, record.change_set.effective_height)"
)


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_activation_rust")


def mutate(items, name, before, after):
    assert items[name].count(before) == 1
    return {**items, name: items[name].replace(before, after)}


@pytest.mark.parametrize(("name", "before", "after"), [
    ("support", ".all(|member|", ".any(|member|"),
    ("member", "attestations.iter().any(", "attestations.iter().all("),
    ("counts", "height < self.valid_until", "height <= self.valid_until"),
    ("covers", "end <= self.valid_until", "end < self.valid_until"),
    ("covers", "start < end", "start <= end"),
    ("engine", "previous >= id", "previous > id"),
    ("check_attestation", "attestation.successor != change_set.successor", "attestation.successor != change_set.predecessor"),
])
def test_source_decision_changes_translation(gate, name, before, after):
    items = mutate(gate.read_items(), name, before, after)
    assert gate.generate(items) != gate.OUTPUT.read_text()


@pytest.mark.parametrize(("name", "before", "after"), [
    ("activate", "wtx.runtime_change_sets.insert(id, record);", ""),
    ("window_end", "checked_add", "saturating_add"),
    ("in_window", "height < end", "height <= end"),
    ("has_later", "height.saturating_add(1) < end", "height.saturating_add(1) <= end"),
    ("activate", "!waiting && ready", "ready"),
    ("activate", "waiting = true;", "waiting = false;"),
    ("activate", "waiting\n                ||", "false ||"),
    ("activate", "== record.change_set.predecessor", "!= record.change_set.predecessor"),
    ("activate", "redemption::check_transition(&*wtx, &applied.selection, record.change_set.effective_height)",
     "redemption::check_transition(&*wtx, &current, record.change_set.effective_height)"),
    ("activate", "redemption::check_transition(&*wtx, &applied.selection, record.change_set.effective_height)",
     "redemption::check_transition(&*wtx, &applied.selection, height)"),
    ("amx_protocol_error", "None => Ok(Self::Amx(error))", "None => Err(error)"),
    ("amx_preparation", "Self::census(world, amx)", "Self::of(world)"),
    ("amx_activation", "error.protocol_failure()?.to_string()", "error.to_string()"),
    ("amx_activation", "funding::broken_by(capture, before, &next.selection",
     "funding::broken_by(capture, after, &next.selection"),
    ("amx_pairing", "if was != next", "if was == next"),
    ("activate", ".with_registered(wtx, now_ms)", ""),
    ("activate", "LiveObligations::for_activation(wtx)", "LiveObligations::of(wtx)"),
    ("activate", "activation_lapse(wtx, &current, &applied.selection)", "activation_lapse(wtx, &current, &current)"),
    ("activate", "support_refusal = Some(amx_refusal);", "let _ = amx_refusal;"),
    ("activate", "Ok(Some(amx_gap)) => {", "Ok(Some(_)) => {}, Ok(Some(amx_gap)) => {"),
    ("check_attestation", "change_set.effective_height, end", "change_set.effective_height, end - 1"),
    ("activate", "wtx.runtime_definitions.insert(definition, descriptor);", ""),
    ("activate", "projected_output_support(&*wtx, &applied.selection)",
     "projected_output_support(&*wtx, &current)"),
    ("activate", "support_refusal = Some(original.into_block_start(height));", "let _ = original;"),
    ("activate", "ballot_capacity::installation_lapse", "other::installation_lapse"),
    ("activate", "support_refusal = Some(original);", "let _ = original;"),
    ("activate", "Ok(Some(reason)) => {", "Ok(Some(_)) if height > 0 => {}, Ok(Some(reason)) => {"),
    ("activate", "support_refusal = Some(crate::state::StateStorageAdmissionError::UnsupportedRuntime",
     "let _ = Some(crate::state::StateStorageAdmissionError::UnsupportedRuntime"),
    ("activate", "let named = record.change_set.successor;", "let named = record.change_set.predecessor;"),
    ("activate", "!super::catalog::sccp::retains_profiles", "super::catalog::sccp::retains_profiles"),
    ("activate", "!super::catalog::sccp::retains_profiles(&*wtx, &applied.selection)",
     "!super::catalog::sccp::retains_profiles(&*wtx, &current)"),
    ("activate", "!crate::smartcontracts::isi::sccp::risk::preserves_obligations",
     "crate::smartcontracts::isi::sccp::risk::preserves_obligations"),
    ("activate", "catalog::private_settlement_padding::check_transition", "other::check_transition"),
    ("activate", SPONSORSHIP_CHECK, SPONSORSHIP_CHECK.replace("&applied.selection", "&current")),
    ("activate", SPONSORSHIP_CHECK, SPONSORSHIP_CHECK.replace("&*wtx", "&*other")),
    ("activate", SPONSORSHIP_CHECK, SPONSORSHIP_CHECK.replace("record.change_set.effective_height", "height")),
    ("activate", "soracloud_service_permission::check_transition", "other::check_transition"),
    ("activate", "vault_deposit_query::validate_transition", "other::validate_transition"),
    ("activate", "catalog, &record.change_set, &current, &applied.selection,",
     "catalog, &record.change_set, &current, &current,"),
    ("activate", "sorafs_reliability::check_transition(&*wtx, &current, &applied.selection, now_ms)",
     "sorafs_reliability::check_transition(&*wtx, &current, &applied.selection, 0)"),
    ("activate", "Ok(index) => index,", "Ok(_) => std::collections::BTreeMap::new(),"),
    ("activate", "wtx.smart_contract_state.insert(key, value);", ""),
    ("engine", "selection.check_closure(&lookup)?;", ""),
    ("activate", "catalog::parliament_runtime_enactment::check_transition(&*wtx, &current, &applied.selection)",
     "catalog::parliament_runtime_enactment::check_transition(&*wtx, &current, &current)"),
    ("verify", ".verify(&self.attestation.validator, &payload)", ".verify(&self.attestation.validator, &[])"),
    ("support", "member_supports(member, attestations, change_set, height)",
     "member_supports(member, attestations, change_set, 0)"),
    ("check_attestation", "prior.validator == attestation.validator", "true"),
    ("check_attestation", "< retained", "> retained"),
    ("check_attestation", "< retained", "<= retained"),
    ("check_attestation", "(attestation.valid_until, attestation.tested_checkpoint)",
     "(attestation.tested_checkpoint, attestation.valid_until)"),
    ("record", "record.attestations[index] = signed", "record.attestations.insert(index, signed)"),
    ("submit", "record_attestation(&mut record, signed);", ""),
    ("submit", "state_transaction.block_height()", "state_transaction.block_height() - 1"),
    ("submit", "&state_transaction.world,", "&other_world,"),
    ("submit", "error.map_rejection(", "error.map_deferral("),
    ("support_committee", "scheduled_committee(world, height)", "scheduled_committee(world, height + 1)"),
    ("support_committee", "peers.iter()", "peers.iter().rev()"),
    ("support_committee", "map_err(schedule_attempt_error)?", "unwrap_or_default()"),
    ("schedule_error", "ExecutionAttemptError::Deferred(original.into()),", "ExecutionAttemptError::Rejected(original),"),
    ("scheduled_committee", "world.consensus_schedule()", "world.commit_topology()"),
    ("scheduled_committee", "!schedule.is_well_formed()", "false"),
    ("scheduled_committee", "schedule.ready(height)?", "schedule.ready(height - 1)?"),
    ("scheduled_committee", "config.height_config()?;", ""),
    ("slot_height", "config.height,", "config.height + 1,"),
    ("slot_lookup", "entry.height() == height", "entry.height() <= height"),
    ("slot_ready", "self.get(height)", "self.get(height + 1)"),
    ("slot_ready", "=> Err(ScheduleError::Epoch(", "=> Ok(previous_slot("),
    ("slot_ready", "None => Err(ScheduleError::Malformed)", "None => Ok(previous)"),
])
def test_missing_effect_fails_translation(gate, name, before, after):
    items = mutate(gate.read_items(), name, before, after)
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate(items)


def test_private_sponsorship_must_check_the_successor_and_lapse_on_refusal(gate):
    items = gate.read_items()
    body = items["activate"]
    start = body.index(f"if let Err(reason) = super::{SPONSORSHIP_CHECK}")
    guard = body[start:body.index("}", start) + 1]
    assert "n .privateSponsorship &&" in gate.generate(items)
    for replacement in (
        "",
        guard.replace("&applied.selection", "&current"),
        guard.replace("return false;", "return true;"),
    ):
        with pytest.raises(subprocess.CalledProcessError):
            gate.generate(mutate(items, "activate", guard, replacement))


def test_vault_deposit_must_check_the_scheduled_transition_and_lapse_on_refusal(gate):
    items = gate.read_items()
    body = items["activate"]
    start = body.index("if let Err(reason) = super::vault_deposit_query::validate_transition(")
    guard = body[start:body.index("}", start) + 1]
    assert "n .vaultDeposit &&" in gate.generate(items)
    for replacement in (
        "",
        guard.replace("catalog,", "other_catalog,"),
        guard.replace("&record.change_set", "&other.change_set"),
        guard.replace("&current", "&applied.selection"),
        guard.replace("&applied.selection", "&current"),
        guard.replace("return false;", "return true;"),
    ):
        with pytest.raises(subprocess.CalledProcessError):
            gate.generate(mutate(items, "activate", guard, replacement))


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


@pytest.mark.parametrize(("owner", "declaration"), [
    ("runtime/catalog.rs", "pub(crate) mod private_sponsorship;"),
    ("runtime.rs", "pub(crate) mod vault_deposit_query;"),
])
def test_activation_cannot_redirect_the_native_module(gate, monkeypatch, owner, declaration):
    gate.check_module_wiring()
    path = gate.ROOT / "crates/iroha_core/src" / owner
    source = path.read_text()
    assert source.count(declaration) == 1
    changed = source.replace(declaration, '#[path = "other.rs"]\n' + declaration)
    read = Path.read_text
    monkeypatch.setattr(Path, "read_text", lambda p: changed if p == path else read(p))
    with pytest.raises(ValueError, match="unexpected module owner or path"):
        gate.check_module_wiring()


def test_private_sponsorship_is_a_required_native_lapse_guard(gate):
    items = gate.read_items()
    body = items["activate"]
    start = body.index(f"if let Err(reason) = super::{SPONSORSHIP_CHECK}")
    guard = body[start:body.index("}", start) + 1]
    consent = "if let Err(reason) = super::deferred_consent::check_transition("
    assert body.index("ReleaseSupport::Supported") < body.index(consent) < start
    assert start < body.index("super::catalog::private_settlement_padding::check_transition(")
    assert guard.count("return false;") == 1
    missing = body.replace(guard, "")
    for changed in (
        missing,
        missing.replace(consent, guard + "\n" + consent),
        body.replace(guard, guard.replace("return false;", "return true;")),
    ):
        with pytest.raises(subprocess.CalledProcessError):
            gate.generate({**items, "activate": changed})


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
