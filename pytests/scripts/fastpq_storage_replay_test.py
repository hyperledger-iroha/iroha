"""Regression tests for the Rust and Lean quantity and capacity comparisons."""

import importlib
from pathlib import Path
import shutil

import pytest


@pytest.fixture
def replay(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_storage_replay")


def test_vectors_and_little_endian_limbs(replay):
    samples = list(replay.vectors())
    assert len(samples) == 106
    assert {s for _, _, s in samples} == {0, 28}
    for x, y, scale in samples:
        assert (x + y) // 10**scale < 2**511
        assert sum(w << (32 * i) for i, w in enumerate(replay.limbs(x))) == x
    assert replay.limbs(2**608 - 1) == [2**32 - 1] * 19
    for bad in (-1, 2**608):
        with pytest.raises(ValueError):
            replay.limbs(bad)


def test_compare_detects_shifted_and_missing_rows(replay, monkeypatch):
    monkeypatch.setattr(replay, "vectors", lambda: [])
    monkeypatch.setattr(replay, "effects", lambda: [])
    monkeypatch.setattr(replay, "STRIDES", [32])
    monkeypatch.setattr(replay, "COUNTS", [2])
    replay.compare(["32 2 4"], ["32 2 4"])
    for left, right in [([], []), (["32 2 2"], ["32 2 4"]), (["32 2 2"], ["32 2 2"])]:
        with pytest.raises(ValueError):
            replay.compare(left, right)


def test_rust_and_lean_sources_use_checked_definitions(replay):
    source = replay.rust_source()
    assert "limb_overflow || carry_overflow" in source
    assert "limb_underflow || borrow_underflow" in source
    assert "canonical_magnitude_fits(limbs, scale)" in source
    assert "v.try_reserve(count)" in source
    assert "fn check_effect_arithmetic(" in source
    assert {kind for kind, _, ok in replay.effects() if ok} == {"transfer", "mint", "burn", "retire"}
    assert len(list(replay.effects())) == 30
    lean = replay.lean_source()
    assert "run plus" in lean and "run minus" in lean and "Vec.capacity" in lean


def test_compiled_storage(replay, capsys):
    cache = replay.ROOT / "formal/lean/.lake/build/lib/lean/Fastpq/Security"
    if (not shutil.which("rustc") or not shutil.which("lake")
            or any(not (cache / (name + ".olean")).exists() for name in ("QuantityWords", "EffectExecution", "RuntimeVec"))):
        pytest.skip("requires rustc, lake and lake build Fastpq")
    replay.main()
    assert "106 checked quantity pairs, 49 empty Vec reservations and 30 ledger arithmetic cases" in capsys.readouterr().out
