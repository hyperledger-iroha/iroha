"""Pin the corpus read by the production closure builder to the values it certifies."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_corpus_closure_refinement")


def test_current_builder_lowers(gate):
    assert gate.lower(gate.sources()) == gate.OUTPUT.read_text()


@pytest.mark.parametrize(("item", "before", "after"), [
    ("build", "corpus.belongs_to(context)", "true"),
    ("build", "aye: counts.aye", "aye: counts.nay"),
    ("build", "corpus_root: *corpus.root()", "corpus_root: *context.list_digest()"),
    ("build", "accepted_ballots: corpus.accepted()", "accepted_ballots: counts.aye"),
    ("build", "narrow: decision.narrow", "narrow: false"),
    ("build", "record.validate(policy)?;", ""),
    ("clock", "checked_add", "wrapping_add"),
    ("matches", "self.seats == context.seats()", "true"),
])
def test_changed_builder_refused(gate, item, before, after):
    actual = gate.sources()
    assert actual[item].count(before) == 1
    actual[item] = actual[item].replace(before, after)
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.lower(actual)
