"""Guard the source of block-start worklist ordering, lookup and publication."""
import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_worklist_refinement")


@pytest.fixture(scope="module")
def items(gate):
    return gate.sources()


def test_worklist_matches_rust(gate, items):
    assert gate.generate(items) == gate.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "before", "after"), [
    ("activate", "record.change_set.effective_height <= height", "record.change_set.effective_height == height"),
    ("activate", "record.status == ChangeSetStatusV1::Scheduled", "record.status != ChangeSetStatusV1::Scheduled"),
    ("activate", "(record.change_set.effective_height, *id)", "(*id, record.change_set.effective_height)"),
    ("activate", "due.sort_unstable();", "due.reverse();"),
    ("activate", "for (_, id) in due {", "for (_, id) in due.into_iter().rev() {"),
    ("activate", "wtx.runtime_change_sets.get(&id).cloned()", "wtx.runtime_change_sets.values().next().cloned()"),
    ("activate", "else {\n            continue;", "else {\n            break;"),
    ("activate", "waiting = true;", "waiting = false;"),
    ("activate", "!waiting && ready", "ready"),
    ("activate", "record.has_later_height(height)", "true"),
    ("activate", "wtx.runtime_change_sets.insert(id, record);", "wtx.runtime_change_sets.clear();"),
    ("activate", "live.get_or_insert_with", "live.get_or_insert"),
    ("activate", "with_registered(wtx, now_ms)", "with_registered(wtx, 0)"),
    ("identity", "    Ord,", ""),
    ("identity", "[u8; 32]", "[u16; 16]"),
])
def test_block_worklist_mutation_is_detected(gate, items, item, before, after):
    assert items[item].count(before) == 1
    with pytest.raises(subprocess.CalledProcessError):
        gate.generate({**items, item: items[item].replace(before, after)})


@pytest.mark.parametrize(("path", "before", "after"), [
    ("CORE", "AppliedChangeSet, ChangeSetEndorsementV1, ChangeSetId,", "AppliedChangeSet, ChangeSetEndorsementV1, AnotherId as ChangeSetId,"),
    ("LIFECYCLE", "pub struct ChangeSetId(pub [u8; 32]);", "#[cfg(test)] pub struct ChangeSetId(pub [u8; 32]);"),
])
def test_sort_key_comes_from_the_live_lifecycle_module(gate, tmp_path, monkeypatch, path, before, after):
    for relative in (gate.CORE, gate.LIFECYCLE):
        source = (gate.ROOT / relative).read_text()
        if relative == getattr(gate, path):
            assert source.count(before) == 1
            source = source.replace(before, after)
        copy = tmp_path / relative
        copy.parent.mkdir(parents=True, exist_ok=True)
        copy.write_text(source)
    monkeypatch.setattr(gate, "ROOT", tmp_path)
    with pytest.raises((ValueError, subprocess.CalledProcessError)):
        gate.generate(gate.sources())
