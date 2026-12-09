"""Detect changes to restored Parliament certificate identity, jury and result-table checks."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_restore_refinement")


def test_current_restore_lowers(gate):
    assert gate.lower(gate.sources()) == gate.OUTPUT.read_text()


@pytest.mark.parametrize(("method", "before", "after"), [
    ("headSubject", "GovernanceExpectedHeadV1::Present(head) => head.subject_id", "GovernanceExpectedHeadV1::Present(head) => head.head_root"),
    ("headValid", "head.version != 0", "true"),
    ("purposeAdmits", "ProposalKind::RuntimeUpgrade(_)", "ProposalKind::Other(_)"),
    ("production", "Self::Qualified(_) | Self::NetworkBootstrap(_)", "Self::CandidateTesting(_)"),
    ("terminal", "!self.purpose.is_production()", "true"),
    ("build", "self.results.values().cloned().collect()", "self.results.values().rev().cloned().collect()"),
    ("build", "self.effect_preimage_hash", "[0; 32]"),
    ("build", "self.attempt.sequence", "0"),
    ("sealedBody", "self.bodies.get(&body)", "self.bodies.values().next()"),
    ("validateResult", "self.attempt.risk_tier", "RiskTierV1::Routine"),
    ("bodies", "*body != state.sealed.body", "*body == state.sealed.body"),
    ("bodies", "self.sealed_body(*body) != Some(&binding.sealed)", "false"),
    ("bodies", "self.validate_result(binding)?;", ""),
    ("bodies", "self.check_closure(&binding.sealed, &ballot.closure, network_id)?;", ""),
    ("restore", "self.validate_restored_bodies(network_id)?;", ""),
    ("restore", "*certificate != self.build_certificate()", "false"),
    ("restore", "certificate.validate_checked_v1()?;", ""),
])
def test_changed_restore_refused(gate, method, before, after):
    actual = gate.sources()
    assert actual[method].count(before) == 1
    actual[method] = actual[method].replace(before, after)
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.lower(actual)
