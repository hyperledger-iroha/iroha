"""Tests of the conformance-vector checker for the Lean instruction models."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "isi_conformance", ROOT / "scripts" / "formal" / "isi_conformance.py"
)
assert SPEC is not None and SPEC.loader is not None
isi_conformance = importlib.util.module_from_spec(SPEC)
sys.modules["isi_conformance"] = isi_conformance
SPEC.loader.exec_module(isi_conformance)


def case(name: str, outcome: dict) -> dict:
    """One vector with the given outcome."""
    return {"name": name, "outcome": outcome}


def vectors(*cases: dict) -> dict:
    """A vector file."""
    return {"schema": isi_conformance.SCHEMA, "cases": list(cases)}


OK = {"ok": {key: [] for key in isi_conformance.SUCCESSOR}}


def test_current_files_pass():
    produced = {"a.json": vectors(case("x", OK), case("y", {"err": "policy"}))}
    committed = {name: isi_conformance.render(content) for name, content in produced.items()}
    assert isi_conformance.problems_of(produced, committed, {"a.json"}) == []


def test_a_changed_outcome_is_stale():
    produced = {"a.json": vectors(case("x", {"err": "policy"}))}
    committed = {"a.json": isi_conformance.render(vectors(case("x", OK)))}
    problems = isi_conformance.problems_of(produced, committed, {"a.json"})
    assert any("stale" in problem for problem in problems)


def test_missing_extra_and_unread_files_are_reported():
    produced = {"a.json": vectors(case("x", OK))}
    committed = {"b.json": "{}\n"}
    problems = isi_conformance.problems_of(produced, committed, {"c.json"})
    assert any("a.json is not committed" in problem for problem in problems)
    assert any("b.json is committed but no case module" in problem for problem in problems)
    assert any("a.json is not read" in problem for problem in problems)
    assert any("reads c.json" in problem for problem in problems)


def test_malformed_vectors_are_rejected():
    content = vectors(
        case("x", OK),
        case("x", {"err": "policy"}),
        case("y", {"err": "nonsense"}),
        case("z", {"ok": {"balances": []}}),
        case("w", {}),
    )
    content["schema"] = "other"
    problems = isi_conformance.shape_problems("a.json", content)
    assert any("schema" in problem for problem in problems)
    assert any("case x is repeated" in problem for problem in problems)
    assert any("unknown class nonsense" in problem for problem in problems)
    assert any("case z has an incomplete successor" in problem for problem in problems)
    assert any("case w has no outcome" in problem for problem in problems)
    assert isi_conformance.shape_problems("e.json", vectors()) == ["e.json: no cases"]


def test_the_rust_test_reads_every_committed_file():
    committed = {path.name for path in isi_conformance.VECTORS.glob("*.json")}
    assert committed
    assert committed <= isi_conformance.rust_files()


def test_committed_files_are_well_formed():
    for path in isi_conformance.VECTORS.glob("*.json"):
        text = path.read_text(encoding="utf-8")
        content = json.loads(text)
        assert isi_conformance.shape_problems(path.name, content) == []
        assert isi_conformance.render(content) == text
