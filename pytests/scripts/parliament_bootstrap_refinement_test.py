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
    ("decode", "certificate.verify()?;", "", False),
    ("decode", ".zip(&self.plan.committee)", ".zip(self.plan.committee.iter().rev())", False),
    ("verified", "Err(original.into())", "Ok(None)", False),
    ("scoped", "plan.network_id != network", "plan.network_id == network", False),
    ("scoped", "|| !decision.names(&plan)", "", False),
    ("decision", "if is_deployment(chain_id, network)", "if false", False),
    ("decision", "chain_id.as_str() != super::sorafs_repair::TAIRA_CHAIN", "false", False),
    ("decision", "ExecutionAttemptError::Deferred(original) => Err(original)",
     "ExecutionAttemptError::Deferred(_) => Ok(None)", False),
    ("names", "Self::Owner => !by_operator", "Self::Owner => true", False),
    ("names", "by_operator && plan.runtime_proposer == *operator", "by_operator", False),
    ("sender", "operator == *sender", "true", False),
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


def test_operator_rule_digest_is_the_retained_rule(gate, tmp_path, monkeypatch):
    original = gate.ROOT
    names = [gate.DATA, gate.PURPOSE, gate.REPAIR,
             "specs/runtime/parliament-bootstrap-genesis-operator-v1.json"]
    for name in names:
        target = tmp_path / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes((original / name).read_bytes())
    monkeypatch.setattr(gate, "ROOT", tmp_path)
    gate.check_operator_rule(None)
    for name, old, new in [
        (names[3], "All four scheduled validators", "Three scheduled validators"),
        (gate.PURPOSE, "GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1", "OTHER_RULE"),
        (gate.REPAIR, "fc56984b-", "00000000-"),
    ]:
        path = tmp_path / name
        text = path.read_text()
        assert old in text
        path.write_text(text.replace(old, new))
        with pytest.raises(ValueError):
            gate.check_operator_rule(None)
        path.write_text(text)
