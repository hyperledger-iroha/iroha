"""Negative controls for production proposal and closure query operands."""

import importlib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("parliament_binding_refinement")


def test_installed_bindings_lower_to_checked_program(gate):
    assert gate.lower(gate.sources()) == gate.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "before", "after"), [
    ("proposal", "self.attempt.sequence", "0"),
    ("proposal", "!= content", "== content"),
    ("proposal", "self.effect_preimage_hash !=", "self.effect_preimage_hash =="),
    ("bindings", "|| self.proposal_digest", "&& self.proposal_digest"),
    ("bindings", "self.validate_proposal_bindings()?;", ""),
    ("matchesSeal", "closure.governance_attempt_id !=", "closure.governance_attempt_id =="),
    ("matchesSeal", "height <= self.sortition_request", "height < self.sortition_request"),
    ("underTier", "checked_add(1)", "saturating_add(1)"),
    ("underTier", "decision.narrow != self.narrow", "decision.narrow == self.narrow"),
    ("validateClosure", "self.seats > target_seats", "self.seats >= target_seats"),
    ("validateApproval", "self.closure.result_root()? != self.result_root", "false"),
    ("closure", "closure.network_id != *network_id", "closure.network_id != closure.network_id"),
    ("closure", "self.attempt.id, closure", "self.attempt.proposal_content_id, closure"),
])
def test_binding_changes_require_a_new_proof(gate, item, before, after):
    items = gate.sources()
    assert items[item].count(before) == 1
    items[item] = items[item].replace(before, after)
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.lower(items)
