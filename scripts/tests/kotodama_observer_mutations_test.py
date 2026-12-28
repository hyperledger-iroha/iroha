"""Check the reviewed observer mutations remain distinct and target real proof bodies."""

from pathlib import Path
import runpy


def test_observer_mutations(monkeypatch):
    scripts = Path(__file__).resolve().parents[1] / "formal"
    monkeypatch.syspath_prepend(str(scripts))
    checker = runpy.run_path(str(scripts / "kotodama_observer_mutations.py"))
    model = checker["MODEL"].read_text(encoding="utf-8")
    changes = checker["MUTATIONS"]
    variants = set()
    for _, theorem, old, new in changes:
        source = checker["flow"].mutate(model, old, new)
        assert source != model
        assert checker["flow"].theorem_lines(source, theorem)
        variants.add(source)
    assert len(variants) == len(changes) == len({row[0] for row in changes}) == 10
