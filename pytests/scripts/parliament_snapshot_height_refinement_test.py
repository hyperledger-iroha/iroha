"""Mutate the production committed-height checks on retained attempts and certificates."""
import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_snapshot_height_refinement")


@pytest.fixture(scope="module")
def items(gate):
    return gate.sources()


def test_snapshot_source_correspondence(gate, items):
    assert gate.generate(items) == gate.OUTPUT.read_text()


@pytest.mark.parametrize("expr", [
    "anchor.height", "closure.casting_clock_height", "binding.sealed.sortition_request.request_height",
    "binding.sealed.sortition_request.pulse_height", "binding.result_height", "generation.request_height",
    "generation.slot", "election.request.request_height", "election.request.pulse_height",
    "body.sealed.sortition_request.request_height", "body.sealed.sortition_request.pulse_height",
])
def test_exact_cut_is_admissible(gate, items, expr):
    before = f"{expr} > height"
    assert items["height"].count(before) == 1
    changed = items["height"].replace(before, f"{expr} >= height")
    assert gate.generate({**items, "height": changed}) != gate.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "before", "after"), [
    ("height", "binding.result_height > height", "false"),
    ("height", "generation.draw().is_some()", "true"),
    ("height", "future(draw.at)", "false"),
    ("height", "future(lapse.at)", "false"),
    ("generation_draw", "| AnonymousGenerationStatusV1::AssentDrawn { draw, .. }", ""),
    ("generation_draw", "Some(draw.as_ref())", "None"),
    ("height", "certificate.body_bindings.iter().any(future_binding)", "false"),
    ("height", "self.results.values().any(future_binding)", "false"),
    ("height", "future_closure(&ballot.closure)", "false"),
    ("height", "future(execution.at)", "false"),
    ("cut", ".validate_restored_height_v1(height)", ".validate_restored_height_v1(u64::MAX)"),
    ("cut", "in attempts.iter()", "in attempts.iter().take(1)"),
])
def test_removed_ceiling_or_bypassed_world_call_is_rejected(gate, items, item, before, after):
    assert items[item].count(before) >= 1
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate({**items, item: items[item].replace(before, after, 1)})


@pytest.mark.parametrize(("item", "before", "after"), [
    ("cut", "attempt.validate(network_id).map_err(refuse)?;", ""),
    ("cut", "attempt.validate(network_id).map_err(refuse)?;", "let _ = attempt.validate(network_id);"),
    ("cut", "attempt.validate(network_id)", "attempt.validate(&NetworkId::default())"),
    ("cut", ".validate_restored_retry_v1(|previous| attempts.get(previous))", ".validate_restored_retry_v1(|_| Some(attempt))"),
    ("cut", "for (id, attempt) in attempts.iter() {\n        let refuse", "for (id, attempt) in attempts.iter().skip(1) {\n        let refuse"),
    ("cut", "boards.remove(id).unwrap_or_default()", "boards.remove(&Default::default()).unwrap_or_default()"),
    ("cut", "election_credentials(registrations, accepted)", "election_credentials(registrations, &Default::default())"),
    ("cut", "purpose_authority(\n                    cut,", "purpose_authority(\n                    another_cut,"),
    ("cut", "authority.as_ref() != Some(bootstrap)", "false"),
    ("cut", "validate_runtime_enactments(cut, height)?;", ""),
    ("cut", "if attempt.purpose().is_production()", "if false"),
    ("cut", "pending_production |= !attempt.is_terminal()", "pending_production = false"),
    ("cut", "!attempt.is_terminal() && !proposers.insert(&proposal.motion.proposer)", "false"),
    ("cut", "proposers.insert(&proposal.motion.proposer)", "proposers.insert(id)"),
    ("cut", "if !attempt.is_terminal() && !proposers.insert", "if !proposers.insert"),
    ("cut", "if pending_production {", "if !pending_production {"),
    ("cut", "require_production_support(\n            cut.runtime_selection(),", "require_production_support(another_selection,"),
    ("cut", "validate_sccp_proposals(cut, network_id)?;", ""),
    ("cut", "restore_attempt_refusal(id, error)", "restore_attempt_refusal(id, fake)"),
    ("cut", "ballot_capacity::validated_parameters(cut)", "ballot_capacity::validated_parameters(other)"),
    ("cut", "if attempts.get(&attempt).is_none()", "if false"),
    ("cut", "board.entries.iter().any(|entry| entry.height > height)", "false"),
    ("cut", "let derived = derived_due_index(cut);", "let derived = due.clone();"),
    ("cut", "due.len() > usize::from(ParliamentBallotParametersV1::MAX_NONTERMINAL_ATTEMPTS)", "false"),
    ("cut", "sources.insert((source.height, index))", "true"),
    ("cut", "u32::try_from(source.input_index)", "u32::try_from(0u64)"),
    ("max_nonterminal", "u16 = 16;", "u16 = 17;"),
    ("election_credentials", ".get(assignment)", ".get(&Default::default())"),
    ("derived_due_index", ".filter(|(_, attempt)| !attempt.is_terminal())", ".filter(|_| true)"),
    ("members", '"parliament_anonymous_due"', '"parliament_anonymous_registrations"'),
])
def test_world_source_requires_both_validations_on_same_attempt(gate, items, item, before, after):
    assert items[item].count(before) == 1
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate({**items, item: items[item].replace(before, after)})
