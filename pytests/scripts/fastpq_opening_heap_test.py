"""Check the q77 allocation replay using rustc and the repository's local source slices."""

import importlib
from pathlib import Path
import shutil

import pytest


@pytest.fixture
def planner(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_opening_heap")


def test_exact_items(planner):
    rust = planner.rust_source()
    for name, anchors in (
        ("deep_proof.rs", ("fn plan(", "    pub(super) fn new(queries:")),
        ("merkle_multiproof.rs", ("fn reserved<T>(", "    pub(super) fn new(")),
    ):
        source = (planner.BACKEND / name).read_text()
        for anchor in anchors:
            assert rust.count(planner.item(source, anchor)) == 1
            with pytest.raises(ValueError, match="found 2"):
                planner.item(source + "\n" + source, anchor)
    with pytest.raises(ValueError, match="found 0"):
        planner.item("", "fn reserved<T>(")


def test_fold_patterns(planner):
    cases = planner.fixtures()
    assert len(cases) == len(set(map(tuple, cases.values())))
    for size in planner.ROUNDS:
        folded = {p % size for p in cases[f"fold-{size}"]}
        width = planner.ROWS // size
        assert len(folded) == (planner.COUNT + width - 1) // width
        assert {0, 1, size - 1} <= {p % size for p in cases[f"edge-{size}"]}


def test_compiled_vectors(planner, tmp_path):
    if not shutil.which("rustc"):
        pytest.skip("requires rustc")
    executable = planner.compile_planner(tmp_path)
    cases = planner.fixtures()
    rows = planner.run([executable], cases)
    assert len(rows) == len(cases)
    for xs, row in zip(cases.values(), rows):
        # Each unpaired node consumes one sibling. Count those by subtracting
        # the current frontier width from twice the next frontier width.
        widths = []
        for size in [planner.ROWS, *planner.ROUNDS]:
            selected = {x % size for x in xs}
            frontier = selected
            siblings = 0
            while size > 1:
                parents = {x // 2 for x in frontier}
                siblings += 2 * len(parents) - len(frontier)
                frontier = parents
                size //= 2
            widths.append((len(selected), siblings))
        lengths = [*widths[0], *(pair[0] for pair in widths[1:])]
        lengths.extend(n for pair in widths[1:] for n in pair)
        lengths.extend([1, 0])
        fields = [tuple(map(int, pair.split(":"))) for pair in row.split(",")]
        assert len(fields) == len(planner.FIELDS) == 19
        assert [n for n, _ in fields] == lengths
        assert all(n <= cap for n, cap in fields)
        assert fields[-2:] == [(1, 1), (0, 0)]
    bad = {
        "few": list(range(76)), "many": list(range(78)),
        "duplicate": [0, *range(76)], "unsorted": list(reversed(range(77))),
        "outside": [*range(76), planner.ROWS],
    }
    assert planner.run([executable], bad) == ["reject"] * len(bad)


def test_mismatch_is_named(planner):
    cases = {"sample": list(range(77))}
    expected = ["1:1"] * len(planner.FIELDS)
    rows = [",".join(expected)]
    planner.compare(cases, rows, rows)
    with pytest.raises(ValueError, match="Lean rows"):
        planner.compare(cases, rows, [])
    with pytest.raises(ValueError, match="expected 19"):
        planner.compare(cases, rows, ["reject"])
    expected[10] = "1:2"
    with pytest.raises(ValueError, match=r"rounds\[1\].siblings"):
        planner.compare(cases, rows, [",".join(expected)])
