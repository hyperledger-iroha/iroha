"""Mutation checks for the q77 typed pre-hash payload projection."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def payload(monkeypatch):
    """Load the projection with its shared Rust token matcher."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_payload_refinement")


def test_projection(payload, monkeypatch, capsys):
    """Both commands read the repository's current Rust and Lean definitions."""
    monkeypatch.setattr(sys, "argv", ["fastpq_payload_refinement.py", "--check"])
    payload.main()
    assert "Matched q77 row" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_payload_refinement.py", "--print"])
    payload.main()
    program = capsys.readouterr().out
    assert program.startswith("def row := base.array 301")
    assert program in payload.LEAN.read_text(encoding="utf-8")


def test_column_projection(payload):
    """The two source widths determine both the retained row and both OOD rows."""
    files = payload.sources()
    files[payload.PUBLIC] = files[payload.PUBLIC].replace(
        "PUBLIC_COLUMN_COUNT: usize = 41;", "PUBLIC_COLUMN_COUNT: usize = 42;")
    program = payload.translate(files)
    assert "base.array 300" in program
    assert program.count("quartic.array 300") == 2
    assert "8*row.count = 2400" in program
    assert "8*ood.count = 19264" in program
    with pytest.raises(ValueError, match="payloads differ"):
        payload.check(files, payload.LEAN.read_text(encoding="utf-8"))


def test_quotient_permutation(payload):
    """A cyclic field reorder changes the encoder and the inverse projections."""
    files = payload.sources()
    files["deep_engine.rs"] = (files["deep_engine.rs"]
        .replace("&pair.low.to_le_bytes()", "&pair.tmp.to_le_bytes()")
        .replace("&pair.high.to_le_bytes()", "&pair.low.to_le_bytes()")
        .replace("&pair.composition_mask.to_le_bytes()", "&pair.high.to_le_bytes()")
        .replace("&pair.tmp.to_le_bytes()", "&pair.composition_mask.to_le_bytes()"))
    assert "(p.mask,p.low,p.high)) (fun p => ⟨p.2.1,p.2.2,p.1⟩)" in payload.translate(files)
    with pytest.raises(ValueError, match="payloads differ"):
        payload.check(files, payload.LEAN.read_text(encoding="utf-8"))


def test_ood_order(payload):
    """Swapping the two typed OOD slices changes the generated Lean codec."""
    files = payload.sources()
    files[payload.BINDING] = files[payload.BINDING].replace(
        ".zip(current.iter().chain(next)", ".zip(next.iter().chain(current)")
    assert "(o.next,o.current,o.quotient)) (fun o => ⟨o.2.1,o.1,o.2.2⟩)" in payload.translate(files)
    with pytest.raises(ValueError, match="payloads differ"):
        payload.check(files, payload.LEAN.read_text(encoding="utf-8"))


@pytest.mark.parametrize(("path", "before", "after"), [
    ("../field.rs", "coefficient.to_le_bytes()", "coefficient.to_be_bytes()"),
    ("../field.rs", "self.coefficients.iter().enumerate()", "self.coefficients.iter().rev().enumerate()"),
    ("../field.rs", "index * 8 + 8", "index * 8 + 7"),
    ("../field.rs", "pub const BYTES: usize = 32;", "pub const BYTES: usize = 31;"),
    ("../field.rs", "0xffff_ffff_0000_0001", "0xffff_ffff_0000_0002"),
    ("../field.rs", "pub fn to_le_bytes(", "#[cfg(test)] pub fn to_le_bytes("),
    ("deep_binding.rs", "u64::from_le_bytes(*word) < MODULUS", "u64::from_le_bytes(*word) <= MODULUS"),
    ("deep_binding.rs", "c >= MODULUS", "c > MODULUS"),
    ("deep_binding.rs", "2 * COMMITTED_COLUMN_COUNT + 2", "2 * COMMITTED_COLUMN_COUNT + 1"),
    ("deep_binding.rs", ".zip(current.iter().chain(next)", ".zip(current.iter().chain(current)"),
    ("deep_binding.rs", "hash_ood(current, next, quotient)", "hash_ood(next, current, quotient)"),
    ("deep_binding.rs", "ood_bytes(current, next, quotient)", "ood_bytes(next, current, quotient)"),
    ("deep_engine.rs", "&pair.high.to_le_bytes()", "&pair.low.to_le_bytes()"),
    ("deep_engine.rs", "bytes[32..64].copy_from_slice", "bytes[31..63].copy_from_slice"),
    ("deep_engine.rs", ".zip(&full[..arity])", ".zip(&full[1..arity])"),
    ("deep_engine.rs", "&bytes[..arity * F::BYTES]", "&bytes[..(arity - 1) * F::BYTES]"),
    ("deep_engine.rs", "value.to_le_bytes()", "value.to_be_bytes()"),
    ("deep_proof/fri_values.rs", "i } else { i - 1 }", "i } else { i }"),
    ("deep_proof/row_values.rs", "RowValues([u64; COMMITTED_COLUMN_COUNT])", "RowValues([u64; 301])"),
    ("deep_geometry.rs", "512, 128]", "512, 127]"),
    ("secret_polynomial.rs", "values.resize_with(length,", "values.resize_with(length - 1,"),
])
def test_reject_unrecognized(payload, path, before, after):
    """Fail closed on changes to shape, order, range checks or slice arithmetic."""
    files = payload.sources()
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        payload.translate(files)


@pytest.mark.parametrize(("before", "after"), [
    ("(limbs x).c3", "(limbs x).c2"),
    ("c.put x.1 ++ other.put x.2", "other.put x.2 ++ c.put x.1"),
    ("(List.ofFn x).flatMap", "(List.ofFn x).reverse.flatMap"),
    ("quartic.array s.arity", "quartic.array (s.arity-1)"),
])
def test_lean_encoder(payload, before, after):
    """Compare each source projection with the actual codec combinators."""
    lean = payload.LEAN.read_text(encoding="utf-8")
    assert before in lean
    with pytest.raises(ValueError, match="payloads differ|unexpected DeepPayload"):
        payload.check(payload.sources(), lean.replace(before, after))


@pytest.mark.parametrize(("module", "before", "after"), [
    ("DecoderRefinement", "ws.flatMap (writeLE 8)", "ws.flatMap (writeLE 7)"),
    ("QuerySampler", "2^64 - 2^32 + 1", "2^64 - 2^32 - 1"),
])
def test_lean_dependencies(payload, monkeypatch, tmp_path, module, before, after):
    """Mutate imported definitions without changing the checked-out Lean sources."""
    lean = payload.LEAN.read_text(encoding="utf-8")
    target = tmp_path / "Security" / payload.LEAN.name
    target.parent.mkdir()
    for path in (payload.LEAN.with_name("DecoderRefinement.lean"),
                 payload.LEAN.parent.parent / "QuerySampler.lean"):
        text = path.read_text(encoding="utf-8")
        if path.stem == module:
            assert before in text
            text = text.replace(before, after)
        (tmp_path / path.relative_to(payload.LEAN.parent.parent)).write_text(text, encoding="utf-8")
    monkeypatch.setattr(payload, "LEAN", target)
    with pytest.raises(ValueError, match=f"unexpected {module}"):
        payload.check(payload.sources(), lean)
