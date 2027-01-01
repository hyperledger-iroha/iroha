"""Keep production block-start routing, header fields and committee order tied to Lean."""
import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_block_start_refinement")


@pytest.fixture(scope="module")
def items(gate):
    return gate.sources()


def test_production_block_start_matches(gate, items):
    assert gate.lower(items) == gate.OUTPUT.read_text()


def test_timestamp_width_changes_the_lean_program(gate, items):
    phase = items["phase"].replace("u64::try_from(sb._curr_block", "u32::try_from(sb._curr_block")
    phase = phase.replace(".unwrap_or(u64::MAX);", ".unwrap_or(u32::MAX);", 1)
    assert gate.lower({**items, "phase": phase}) != gate.OUTPUT.read_text()


@pytest.mark.parametrize(("owner", "original", "changed"), [
    ("header", "self.payload.header", "unrelated_header()"),
    ("millis", "from_millis", "from_secs"),
    ("key", "&self.public_key", "&self.other_key"),
    ("ordinary", "self.block_with_pristine_stage(curr_block,", "self.block_with_pristine_stage(other,"),
    ("carrier", "carrier.header(),", "different_header(),"),
    ("start", "self.transactions.admit_before_merge(", "other.transactions.admit_before_merge("),
    ("start", "storage_transactions::is_pool_full,", "|_| true,"),
    ("start", "&self.kura.transaction_history_budget(),", "&other.transaction_history_budget(),"),
    ("start", ".map_err(StateBlockStartError::Membership)?;", ".ok().flatten();"),
    ("start", ".fill_from_preblock(&sb.world, source)", ".fill_from_preblock(&other.world, source)"),
    ("construct", "network_signatures: Vec::new()", "network_signatures: prechecked"),
    ("construct", "Some(SlashObservations::default())", "Some(previous_observations)"),
    ("construct", "_curr_block: curr_block,", "_curr_block: other,"),
    ("construct", "BlockField::new(commit_topology)", "BlockField::new(prev_commit_topology)"),
    ("start", "let now_h = sb._curr_block.height().get();", "let now_h = sb._curr_block.height().get() + 1;"),
    ("start", "Self::apply_block_start_world_transitions(&mut sb, now_h, current_slot)?;",
     "if false { Self::apply_block_start_world_transitions(&mut sb, now_h, current_slot)?; }"),
    ("start", "governance_start::run(&mut sb,", "different_governance::run(&mut sb,"),
    ("tx_height", "self._curr_block.height().get()", "self._curr_block.height().get() - 1"),
    ("phase", "Some(sb.telemetry),\n            None,\n            current_slot,",
     "Some(sb.telemetry),\n            Some(&other_catalog),\n            current_slot,"),
    ("phase", "activation_committee(&wtx, now_h)", "activation_committee(&wtx, now_h - 1)"),
    ("phase", "StateBlockStartError::ExecutionDeferred(original)\n",
     "StateBlockStartError::Policy(original.to_string())\n"),
    ("authority", "record.in_support_window(height)", "record.in_support_window(height + 1)"),
    ("authority", "ChangeSetStatusV1::Scheduled", "ChangeSetStatusV1::Activated"),
    ("authority", "support_committee(wtx, height)", "support_committee(wtx, height + 1)"),
    ("authority", "Ok(Vec::new())", "super::attestation::support_committee(wtx, height)"),
    ("phase", "&mut wtx, now_h, now_ms, &committee)?;", "&mut wtx, now_h, now_ms, &committee).ok();"),
    ("phase", "expire_due(&mut wtx, now_h, now_ms);", "expire_due(&mut wtx, 0, 0);"),
    ("phase", "core::mem::take(wtx.axt_lane_map.materialize())",
     "axt_active_lane_map_at_height(&sb.nexus, now_h + 1)"),
    ("error", "Storage(#[from]", "Storage(#[source]"),
])
def test_changed_input_or_short_circuit_refused(gate, items, owner, original, changed):
    assert items[owner].count(original) == 1
    with pytest.raises((ValueError, subprocess.CalledProcessError)):
        gate.lower({**items, owner: items[owner].replace(original, changed)})
