"""Replay native Parliament worklist membership and tuple order against Lean."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def probe(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("parliament_worklist_replay")


def test_native_worklists_match_lean(probe):
    assert probe.replay() == 36


def test_nested_worklist_cannot_supply_the_probe(probe):
    method = probe.sources()["activate"]
    source = method.replace("let mut due:", "if false { let mut due:").replace("due.sort_unstable();", "due.sort_unstable(); }")
    with pytest.raises(ValueError, match="outer function body"):
        probe.worklist_fragment(source)


@pytest.mark.parametrize(("before", "after"), [
    ("record.change_set.effective_height <= height", "record.change_set.effective_height < height"),
    ("due.sort_unstable();", "due.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));"),
])
def test_changed_native_decisions_disagree_with_lean(probe, monkeypatch, before, after):
    fragment = probe.worklist_fragment

    def changed(method):
        worklist = fragment(method)
        assert worklist.count(before) == 1
        return worklist.replace(before, after)

    monkeypatch.setattr(probe, "worklist_fragment", changed)
    with pytest.raises(ValueError, match="Rust worklist differs from Lean: Rust"):
        probe.replay()
