"""Mutation coverage of both World validation calls in restored State construction."""
import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_snapshot_cuts_refinement")


@pytest.fixture(scope="module")
def items(gate):
    return gate.sources()


def test_snapshot_cut_program_matches_rust(gate, items):
    assert gate.generate(items) == gate.OUTPUT.read_text()


@pytest.mark.parametrize(("before", "after"), [
    ("height.saturating_sub(1)", "height.saturating_sub(0)"),
    ('refused("current")', 'refused("predecessor")'),
    ('refused("predecessor")', 'refused("current")'),
])
def test_translated_height_and_failure_context(gate, items, before, after):
    assert items["cuts"].count(before) == 1
    assert gate.generate({**items, "cuts": items["cuts"].replace(before, after)}) != gate.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "before", "after"), [
    ("cuts", "height.saturating_sub(1)", "height - 1"),
    ("cuts", "&current, chain, network, height", "&current, chain, network, 0"),
    ("cuts", "let current = world.view();", "let current = another.view();"),
    ("cuts", "validate_runtime_enactment_blocks(&current, budget)", "Ok(())"),
    ("cuts", "validate_runtime_enactment_blocks(&previous, budget)", "Ok(())"),
    ("cuts", "validate_runtime_enactment_blocks(&previous, budget)",
     "validate_runtime_enactment_blocks(&world.view(), budget)"),
    ("cuts", "validate_runtime_enactment_blocks(&current, budget)",
     "validate_runtime_enactment_blocks(&current, &Default::default())"),
    ("cuts", "&previous, chain, network", "&world.view(), chain, network"),
    ("cuts", "&previous, chain, network", "&previous, chain, &Default::default()"),
    ("cuts", "&previous, chain, network", "&previous, &Default::default(), network"),
    ("cuts", ".try_block_and_revert(budget)", ".try_block_and_revert(&Default::default())"),
    ("cuts", ".map_err(StateStorageAdmissionError::World)?", ".unwrap_or_else(|_| world.block())"),
    ("cuts", 'refused("current"))?;', 'refused("current")).ok();'),
    ("cuts", "ExecutionDeferred(reason)", "ExecutionStatePublication(reason.to_string())"),
    ("cuts", "VerifierArtifactsUnavailable.into()", "StateUnavailable.into()"),
    ("revert", "mv::BlockMode::Replace", "mv::BlockMode::Ordinary"),
    ("merge_error", "StateStorageAdmission(#[from]", "StateStorageAdmission(#[source]"),
    ("module_owner", 'include!("state/deserialize_world.rs");', '#[cfg(test)] include!("state/deserialize_world.rs");'),
    ("module_owner", "pub(crate) mod deserialize", "pub mod deserialize"),
    ("module_owner", 'include!("state/deserialize_core.rs");',
     'include!("state/deserialize_core.rs"); pub fn unchecked_restore() {}'),
    ("build", "u64::try_from(block_hashes.committed_height())", "u64::try_from(0)"),
    ("build", "&chain_id,\n        &network_id,\n        restored_height,",
     "&chain_id,\n        &Default::default(),\n        restored_height,"),
    ("build", "    validate_parliament_anonymous_tables(\n", "    if emergency_fast { return Ok(dummy); }\n    validate_parliament_anonymous_tables(\n"),
])
def test_bypass_or_changed_world_is_refused(gate, items, item, before, after):
    assert items[item].count(before) == 1
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate({**items, item: items[item].replace(before, after)})
