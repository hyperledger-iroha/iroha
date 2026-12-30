"""Controls for the native certificate scan, public-finding and Confirmation extraction."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture
def rules(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("parliament_certificate_refinement")


def test_certificate_rules_match_live_native_methods(rules):
    assert rules.generate() == rules.OUTPUT.read_text()


@pytest.mark.parametrize(("method", "old", "new"), [
    ("confirms", "request_height > policy_result_height", "request_height >= policy_result_height"),
    ("dispatch", "closure.closure_anchor.height != self.result_height", "closure.closure_anchor.height > self.result_height"),
    ("seal", "self.seats == 0", "self.seats <= 0"),
    ("finding", "pair[0] < pair[1]", "pair[0] <= pair[1]"),
    ("scan", "previous >= binding.sealed.body", "previous > binding.sealed.body"),
    ("scan", "binding.result_height > certified_at.height", "binding.result_height >= certified_at.height"),
])
def test_changed_boundary_changes_lean_program(rules, method, old, new):
    methods = rules.items()
    assert methods[method].count(old) == 1
    methods[method] = methods[method].replace(old, new)
    assert rules.generate(methods) != rules.OUTPUT.read_text()


@pytest.mark.parametrize(("method", "old", "new"), [
    ("dispatch", "sealed.validate_using(governance_attempt_id, policy, identities)?;", ""),
    ("dispatch", "policy\n                            .ballot_policy(risk_tier, sealed.body)", "policy.ballot_policy(RiskTierV1::Standard, sealed.body)"),
    ("locked", "            risk_tier,", "            risk_tier: RiskTierV1::Routine,"),
    ("checked", "&Checked)", "&Installed)"),
    ("finding", "u32::try_from", "u32::from"),
    ("scan", "self.validate_context(identities)?;", ""),
    ("scan", "!elections.insert", "elections.insert"),
    ("scan", ".confirms(&policy.sealed, policy.result_height)", ".confirms(&policy.sealed, confirmation.result_height)"),
    ("certifying", ".or_else(|| self.body(ParliamentBody::PolicyJury))", ""),
])
def test_unsupported_certificate_control_flow_fails_closed(rules, method, old, new):
    methods = rules.items()
    assert methods[method].count(old) == 1
    methods[method] = methods[method].replace(old, new)
    with pytest.raises(subprocess.CalledProcessError):
        rules.generate(methods)
