"""Offline mutations of the Taira retained certificate, lifecycle row and proposer authority."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_bootstrap_refinement")


@pytest.fixture(scope="module")
def sources(gate):
    return gate.sources()


@pytest.mark.parametrize(("key", "old", "new", "translates"), [
    ("path", '"runtime/taira_parliament_bootstrap/certificate"', '"runtime/other/certificate"', False),
    ("taira", "network.as_bytes() == &TAIRA_NETWORK", "true", False),
    ("plan", "self.authorization_digest == TAIRA_2536_COMMITTED_AUTHORIZATION", "true", False),
    ("plan", "id.as_ref() == &TAIRA_2536_COMMITTED_PLAN", "true", False),
    ("plan", "&& !self.matches_committed_2536(proposer)?", "", False),
    ("plan", "proposer_sha256 != TAIRA_2536_PROPOSER_SHA256", "false", False),
    ("plan", "|| !is_taira_2536_parliament_deployment", "&& !is_taira_2536_parliament_deployment", False),
    ("plan", "check_size(self)?;", "", False),
    ("decode", "certificate.verify()?;", "", False),
    ("decode", ".zip(&self.plan.committee)", ".zip(self.plan.committee.iter().rev())", False),
    ("verified", "Err(original.into())", "Ok(None)", False),
    ("scoped", "plan.network_id != network", "plan.network_id == network", False),
    ("activated", "activation > height", "activation >= height", True),
    ("activated", "ChangeSetStatusV1::Activated(activation)", "ChangeSetStatusV1::Lapsed(activation)", True),
    ("row", "record.notice == plan.notice", "record.notice != plan.notice", True),
    ("row", "record.support_window_blocks == std::num::NonZeroU64::MIN", "true", False),
    ("named", "plan.runtime_proposer == *authority", "plan.runtime_proposer != *authority", True),
    ("source", "verified(plan.id())?", "Some([0; 32])", False),
    ("creator", "&& !crate::runtime", "|| !crate::runtime", False),
    ("permission", "world.roles.get(role_id)", "None", False),
])
def test_changed_authority_rule(gate, sources, key, old, new, translates):
    assert sources[key].count(old) == 1
    items = {**sources, key: sources[key].replace(old, new)}
    if translates:
        assert gate.generate(items) != gate.OUTPUT.read_text()
    else:
        with pytest.raises(subprocess.CalledProcessError):
            gate.generate(items)
