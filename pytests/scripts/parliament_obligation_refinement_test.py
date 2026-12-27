"""Check source coupling of obligation expiry, capture aggregation and scoped execution."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_obligation_refinement")


@pytest.mark.parametrize(("name", "old", "new", "supported"), [
    ("live", "now_ms < self.expires_ms", "now_ms <= self.expires_ms", True),
    ("live", ".any(|effect|", ".all(|effect|", True),
    ("census", "captures.push((record.capture.clone(), 1))", "captures.clear()", False),
    ("counted", "registry::live_captures(world, now_ms)", "registry::live_captures(world, 0)", False),
    ("empty", "&& self.registered.is_empty()", "", False),
    ("stranded", "successor, published, &live.registered", "predecessor, published, &live.registered", False),
    ("gap", "capture.broken_by(predecessor, &context, published)", "capture.broken_by(predecessor, successor, published)", False),
    ("context", "current.installed_storage.binary_search(id).is_err()", "current.installed_storage.binary_search(id).is_ok()", True),
    ("broken", "bound.implementation != captured", "bound.implementation == captured", True),
    ("implementation", "binding(&self.nested, wire_id)", "binding(&self.terminal, wire_id)", False),
    ("binding", "binding.wire_id.as_str().cmp(wire_id)", "wire_id.cmp(binding.wire_id.as_str())", False),
    ("executes", "retained && !disabled", "retained || !disabled", False),
    ("closure", "pending.extend(self.default_implementation);", "", False),
])
def test_observed_rule_mutation(gate, name, old, new, supported):
    items = gate.sources()
    assert items[name].count(old) == 1
    items[name] = items[name].replace(old, new)
    if supported:
        assert gate.generate(items) != gate.OUTPUT.read_text()
    else:
        with pytest.raises(subprocess.CalledProcessError):
            gate.generate(items)
