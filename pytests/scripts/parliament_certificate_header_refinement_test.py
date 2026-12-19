"""Mutation and regeneration checks for the native certificate header."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def checker():
    import sys
    path = str(Path(__file__).resolve().parents[2] / "scripts/formal")
    sys.path.insert(0, path)
    try:
        yield importlib.import_module("parliament_certificate_header_refinement")
    finally:
        sys.path.remove(path)


@pytest.fixture(scope="module")
def source(checker):
    return checker.items()


def test_checked_output_matches_live_header(checker, source):
    assert checker.generate(source) == checker.OUTPUT.read_text()


@pytest.mark.parametrize(("name", "before", "after"), [
    ("ctx", "> self.policy.sortition_policy.max_governance_attempt_retries",
     ">= self.policy.sortition_policy.max_governance_attempt_retries"),
    ("ctx", "head.version != 0", "head.version == 0"),
    ("bootstrap", "self.plan != [0; 32]", "self.plan == [0; 32]"),
    ("parts", "pair[0].body >= pair[1].body", "pair[0].body > pair[1].body"),
    ("lifecycle", "self.enactment_delay_ms >", "self.enactment_delay_ms >="),
    ("enough", "capacity < required", "capacity <= required"),
])
def test_changed_threshold_flows_into_lean(checker, source, name, before, after):
    assert source[name].count(before) == 1
    mutant = {**source, name: source[name].replace(before, after)}
    assert checker.generate(mutant) != checker.OUTPUT.read_text()


@pytest.mark.parametrize(("name", "before", "after"), [
    ("ctx", "identities.attempt(self.proposal_content_id, self.governance_attempt_sequence)",
     "identities.attempt(self.proposal_content_id, 0)"),
    ("ctx", "if self.body_bindings.is_empty()", "if false"),
    ("purpose", "qualification == Some(*digest)", "true"),
    ("policy", "&self.lifecycle_policy,", "&other.lifecycle_policy,"),
    ("parts", "check_body_size(required.body, required.target_seats, required.alternate_cap)?;", ""),
    ("sortfields", "!is_integral_bond(minimum_citizenship_bond)", "false"),
    ("binding", "self.capacity_commitment.validate(self.casting_window_ms)?;", ""),
    ("checked", "checked_anonymous_governance_attempt_id_v1(", "other_attempt_id("),
    ("deriveballot", "required_bodies: self.required_bodies.clone()", "required_bodies: other.required_bodies.clone()"),
    ("ballotvalid", "if actual != expected", "if actual == expected"),
    ("target", ".find(|required| required.body == body)", ".find(|required| required.body != body)"),
])
def test_missing_native_gate_or_changed_identifier_refused(checker, source, name, before, after):
    assert source[name].count(before) == 1
    mutant = {**source, name: source[name].replace(before, after)}
    with pytest.raises(subprocess.CalledProcessError):
        checker.generate(mutant)
