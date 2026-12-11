"""Native mutation controls for accepted Parliament ballots, their roots and board storage."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture
def rules(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("parliament_corpus_refinement")


def test_live_corpus_rules_match_native(rules):
    assert rules.generate() == rules.OUTPUT.read_text()


@pytest.mark.parametrize(("name", "before", "after"), [
    ("append", "last >= entry.position()", "last > entry.position()"),
    ("append", "index >= u32::from", "index > u32::from"),
    ("append", "self.counts.abstain += 1", "self.counts.nay += 1"),
    ("position", "(self.height, self.input_index)", "(self.input_index, self.height)"),
    ("valid", "self.height == 0", "self.height != 0"),
])
def test_operand_changes_affect_extracted_semantics(rules, name, before, after):
    bodies = rules.items()
    assert bodies[name].count(before) == 1
    bodies[name] = bodies[name].replace(before, after)
    assert rules.generate(bodies) != rules.OUTPUT.read_text()


@pytest.mark.parametrize(("name", "before", "after"), [
    ("empty", "            context.policy_hash(),", "            context.list_digest(),"),
    ("append", "entry.validate()?;", ""),
    ("append", "let root = corpus_append_root_v1", "self.last_position = Some(entry.position()); let root = corpus_append_root_v1"),
    ("append", "&self.root, index,", "&self.root, 0,"),
    ("append", "self.nullifiers.insert(entry.nullifier, index);", ""),
    ("accepted", "u32::MAX", "0"),
    ("close", "if anchor.timestamp_ms < closing_ms", "if anchor.timestamp_ms <= closing_ms"),
    ("build", "&self.corpus", "&replacement.corpus"),
    ("accept", "self.entries.push(*entry);", ""),
    ("execute", "board.accept(entry)?;", ""),
])
def test_refuses_unsupported_mutation_or_partial_writes(rules, name, before, after):
    bodies = rules.items()
    assert bodies[name].count(before) == 1
    bodies[name] = bodies[name].replace(before, after)
    with pytest.raises(subprocess.CalledProcessError):
        rules.generate(bodies)
