"""Source controls for the concrete sealed-body and immutable-request correspondence."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_seal_refinement")


@pytest.fixture(scope="module")
def methods(gate):
    return gate.sources()


def test_production_seal_lowers(gate, methods):
    assert gate.generate(methods) == gate.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "before", "after"), [
    ("guards", "self.pulse_height <= self.request_height", "self.pulse_height < self.request_height"),
    ("guards", "candidate_count > MAX_PARLIAMENT_CITIZENS_V1", "candidate_count >= MAX_PARLIAMENT_CITIZENS_V1"),
    ("guards", "target_seats > MAX_PARLIAMENT_BODY_TARGET_SEATS_V1", "target_seats >= MAX_PARLIAMENT_BODY_TARGET_SEATS_V1"),
    ("seal", "self.seats == 0", "self.seats != 0"),
    ("max_pool", "65_536", "65_537"),
    ("max_target", "1_000", "1_001"),
])
def test_changed_operand_changes_program(gate, methods, item, before, after):
    assert methods[item].count(before) == 1
    assert gate.generate({**methods, item: methods[item].replace(before, after)}) != gate.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "before", "after"), [
    ("seal", "request.target_seats !=", "request.target_seats =="),
    ("seal", "self.election_attempt_sequence > policy", "self.election_attempt_sequence >= policy"),
    ("seal", "self.election_attempt_id, &self.roster_root", "request.body_election_attempt_id, &self.roster_root"),
    ("checked_request_valid", "validate_checked_v1(None)", "validate_checked_v1(Some(0))"),
    ("installed_request_valid", "request.validate(None).is_ok()", "true"),
    ("validate_checked", "last_consumed_pulse_height, false", "last_consumed_pulse_height, true"),
    ("request_id_checked", "beacon_session_id: self.beacon_session_id", "beacon_session_id: Default::default()"),
    ("instance_id", "roster_root: *roster_root", "roster_root: Default::default()"),
    ("lookup", ".find(", ".rfind("),
])
def test_rewired_request_or_seal_refused(gate, methods, item, before, after):
    assert methods[item].count(before) == 1
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate({**methods, item: methods[item].replace(before, after)})
