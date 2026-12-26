"""Source and Lean mutations for the FASTPQ bounded private RNG stream."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def sampler(monkeypatch):
    """Load the checker with the repository's rustc matcher."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_sampling_refinement")


def test_projection(sampler, monkeypatch, capsys):
    """Regeneration matches the region compiled into the Lean theorems."""
    monkeypatch.setattr(sys, "argv", ["fastpq_sampling_refinement.py", "--check"])
    sampler.main()
    assert "all three mask slices" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_sampling_refinement.py", "--print"])
    sampler.main()
    emitted = capsys.readouterr().out
    assert emitted.startswith("def traceSize := 301 * (2 * 77 + 8)")
    assert emitted in sampler.LEAN.read_text(encoding="utf-8")


@pytest.mark.parametrize(("key", "before", "after", "rule"), [
    ("REPLAY", ".div_ceil(32)", ".div_ceil(31)", "(128 + coordinateLog + 30) / 31"),
    ("PARAMS", "BITS_V1: u32 = 128;", "BITS_V1: u32 = 160;", "(160 + coordinateLog + 31) / 32"),
    ("GEOMETRY", "TRACE_ROWS: usize = 65_536;", "TRACE_ROWS: usize = 32_768;", "2 * 32768"),
    ("CHALLENGE", "QUERY_COUNT: usize = 77;", "QUERY_COUNT: usize = 79;", "79 + 1"),
    ("PUBLIC", "PUBLIC_COLUMN_COUNT: usize = 41;", "PUBLIC_COLUMN_COUNT: usize = 42;", "300 * (2 * 77 + 8)"),
])
def test_size_translation(sampler, key, before, after, rule):
    """Changes to the production geometry change the projected arithmetic."""
    files = sampler.sources()
    path = getattr(sampler, key)
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    assert rule in sampler.translate(files)
    with pytest.raises(ValueError, match="sampler differs"):
        sampler.check(files, sampler.LEAN.read_text(encoding="utf-8"))


@pytest.mark.parametrize(("key", "before", "after"), [
    ("PROVER", "initialize(replay_limits, rng)?", "initialize(replay_limits, rng).unwrap()"),
    ("PROVER", "source()?.into_replay(limits, rng)", "source()?.into_replay(limits, &mut other)"),
    ("SOURCE", "MaskedReplayPlan::new(limits)?", "MaskedReplayPlan::new(other)?"),
    ("REPLAY", "let entropy = ReplayEntropy::sample(plan, rng)?;",
               "let _ = rng.try_next_u64(); let entropy = ReplayEntropy::sample(plan, rng)?;"),
    ("BACKEND", "0xffff_ffff_0000_0001", "0xffff_ffff_0000_0002"),
    ("FIELD", "*coefficient < GOLDILOCKS_MODULUS_V1", "*coefficient <= GOLDILOCKS_MODULUS_V1"),
    ("REPLAY", "for _ in 0..attempts", "for _ in 0..=attempts"),
    ("REPLAY", ".try_next_u64()", ".try_next_u32()"),
    ("REPLAY", "value < GOLDILOCKS_MODULUS", "value <= GOLDILOCKS_MODULUS"),
    ("REPLAY", "return Ok(value)", "return Ok(value % GOLDILOCKS_MODULUS)"),
    ("REPLAY", "fn sample_base(", "#[cfg(test)] fn sample_base("),
    ("REPLAY", "plan.width * plan.trace_mask", "plan.width * (plan.trace_mask - 1)"),
    ("REPLAY", "zeroed(2 * plan.rows)", "zeroed(plan.rows)"),
    ("REPLAY", "quotient.iter_mut().chain(composition.iter_mut())",
               "composition.iter_mut().chain(quotient.iter_mut())"),
    ("REPLAY", "coordinates.iter_mut()", "coordinates.iter_mut().rev()"),
    ("REPLAY", "sample_base(rng, plan.entropy_attempts)?", "sample_base(rng, 4)?"),
    ("REPLAY", "entropy_coordinates - 1", "entropy_coordinates + 1"),
    ("REPLAY", "a.checked_add(b)", "a.saturating_add(b)"),
    ("CHALLENGE", "2 * QUERY_COUNT + 8", "2 * QUERY_COUNT + 7"),
])
def test_reject_changed_tokens(sampler, key, before, after):
    """Reject unrecognized retry, storage, indexing and failure behavior."""
    files = sampler.sources()
    path = getattr(sampler, key)
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        sampler.translate(files)


@pytest.mark.parametrize(("before", "after"), [
    ("base a xs", "base (a+1) xs"),
    ("fill read n rest", "fill read n raw"),
    ("qc.take q,qc.drop q", "qc.drop q,qc.take q"),
    ("(coordinates - 1).log2 + 1", "coordinates.log2"),
])
def test_lean_cursor(sampler, before, after):
    """Reject stale Lean semantics even with untouched Rust sources."""
    lean = sampler.LEAN.read_text(encoding="utf-8")
    assert before in lean
    with pytest.raises(ValueError, match="sampler differs"):
        sampler.check(sampler.sources(), lean.replace(before, after))
