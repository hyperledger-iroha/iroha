"""Rust-to-Lean checks for the q77 Merkle callback and worker schedule."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def merkle(monkeypatch):
    """Load the repository checker and its full token-tree comparison."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_merkle_refinement")


def test_projection(merkle, monkeypatch, capsys):
    """The two generated regions agree with the definitions checked by Lean."""
    monkeypatch.setattr(sys, "argv", ["fastpq_merkle_refinement.py", "--check"])
    merkle.main()
    assert "Matched q77 preflight" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_merkle_refinement.py", "--print"])
    merkle.main()
    program = capsys.readouterr().out
    lean = merkle.LEAN.read_text(encoding="utf-8")
    for name in ("scan", "authentication"):
        begin, end = f"-- Begin translated {name}.", f"-- End translated {name}."
        expected = lean.split(begin)[1].split(end)[0]
        assert program.split(begin)[1].split(end)[0] == expected


def test_sibling_selector(merkle):
    """A changed Rust sibling mask makes a different Lean term."""
    files = merkle.sources()
    files[merkle.MERKLE] = files[merkle.MERKLE].replace("index: index ^ 1,", "index: index ^ 2,")
    assert "j.index ^^^ 2" in merkle.translate(files)["scan"]
    with pytest.raises(ValueError, match="scan differs"):
        merkle.check(files, merkle.LEAN.read_text(encoding="utf-8"))


def test_initial_depth(merkle):
    """The full initial domain and both plans agree on their depth."""
    files = merkle.sources()
    files[merkle.GEOMETRY] = files[merkle.GEOMETRY].replace(
        "LDE_ROWS: usize = 8_388_608;", "LDE_ROWS: usize = 4_194_304;")
    files[merkle.PROOF] = files[merkle.PROOF].replace("max_depth: 23,", "max_depth: 22,")
    assert merkle.translate(files)["authentication"].count(" 22 a.queries") == 2
    with pytest.raises(ValueError, match="authentication differs"):
        merkle.check(files, merkle.LEAN.read_text(encoding="utf-8"))


@pytest.mark.parametrize(("path", "before", "after"), [
    ("merkle_multiproof.rs", "position - first_parent", "first_parent - position"),
    ("merkle_multiproof.rs", "first_parent - paired_before", "first_parent + paired_before"),
    ("merkle_multiproof.rs", "ordinal * chunk_width", "ordinal + chunk_width"),
    ("merkle_multiproof.rs", "hash(1, 0, leaves[0], leaves[0])", "Ok(leaves[0])"),
    ("merkle_multiproof.rs", "if computed != root", "if computed == root"),
    ("merkle_multiproof.rs", "if current[0].1 != root", "if current[0].1 == root"),
    ("merkle_multiproof.rs", "current[position + 1].1", "current[position].1"),
    ("merkle_multiproof.rs", "siblings[consumed]", "siblings[consumed + 1]"),
    ("merkle_multiproof.rs", "MAX_PARALLEL_PARENT_JOBS: usize = 32", "MAX_PARALLEL_PARENT_JOBS: usize = 1"),
    ("merkle_multiproof.rs", "indices[position - 1] >= index", "indices[position - 1] > index"),
    ("deep_proof.rs", "proof.quotients.iter().map(|row| row.index)", "proof.rows.iter().map(|row| row.index)"),
    ("deep_proof.rs", "proof_round.siblings.len() !=", "proof_round.siblings.len() <"),
    ("deep_binding.rs", "BodyFields::Two(&left.into_bytes(), &right.into_bytes())",
     "BodyFields::Two(&right.into_bytes(), &left.into_bytes())"),
    ("deep_binding.rs", "Self::Terminal => Ok((4, 5, 1,", "Self::Terminal => Ok((4, 0, 1,"),
    ("deep_engine.rs", "bytes[32..64].copy_from_slice(&pair.high", "bytes[32..64].copy_from_slice(&pair.low"),
    ("deep_engine.rs", "&proof.quotient_siblings,", "&proof.row_siblings,"),
    ("deep_engine.rs", "hash_parent(oracle, level, index, left, right)",
     "hash_parent(oracle, level, index, right, left)"),
    ("deep_engine.rs", "fn verify_tree(", "#[cfg(test)] fn verify_tree("),
    ("deep_engine.rs", "&proof.rounds[round].siblings", "&proof.rounds[0].siblings"),
])
def test_unrecognized_changes(merkle, path, before, after):
    """Refuse changed geometry, callback arguments, shape checks and worker arithmetic."""
    files = merkle.sources()
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        merkle.translate(files)


@pytest.mark.parametrize("name", ["scan", "authentication"])
def test_unique_regions(merkle, name):
    """An additional marker cannot hide a different checked region."""
    lean = merkle.LEAN.read_text(encoding="utf-8")
    with pytest.raises(ValueError, match="duplicated"):
        merkle.check(merkle.sources(), lean + f"\n-- End translated {name}.\n")
