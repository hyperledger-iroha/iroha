"""Differential checks for the compiled q77 weighted row and Lean evaluator."""

import importlib
from pathlib import Path
import subprocess

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def replay(monkeypatch):
    """Load the standalone replay with its source inspection utilities."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_composition_replay")


def test_vectors(replay):
    """Pin the carry case and the first, middle and last sparse-row terms."""
    vectors = replay.cases()
    assert len(vectors) == 5
    for challenge, row in vectors:
        assert len(challenge) == 4 and len(row) == 301
        assert all(0 <= x < replay.P for x in challenge + row)
    p = replay.P
    assert replay.reference(*vectors[0]) == [p - 1, 0, 0, 0]
    assert vectors[1][0][0]**2 % p == p - 1
    assert (150*(p-1)**2 + 151*(p-1)) >> 128 == 149
    assert replay.reference(*vectors[1]) == [p - 1, 0, 0, 0]
    assert replay.reference(*vectors[2]) == [(1 + 37*7**150) % p, 0, -7**74 % p, 0]
    assert all(replay.reference(*vectors[3]))


def test_replay(replay, capfd):
    """Compile current helpers, compare with Horner, and run Lean on all rows."""
    replay.main()
    assert "Matched 20 Rust and Lean nativeBatchRow limbs" in capfd.readouterr().out


def test_changed_carry(replay, monkeypatch):
    """The independent check catches a compiled carry-reduction mutation."""
    source = replay.harness()
    assert source.count("wraps << 32") >= 1
    monkeypatch.setattr(replay, "harness", lambda: source.replace("wraps << 32", "wraps << 31"))
    with pytest.raises(ValueError, match="weighted row 1 differs"):
        replay.main()


def test_changed_limb(replay, tmp_path):
    """A canonical but wrong fourth output limb must fail in Lean itself."""
    trace = tmp_path / "changed.txt"
    lines = []
    for challenge, row in replay.cases():
        out = replay.reference(challenge, row)
        out[3] = (out[3] + 1) % replay.P
        lines.append(" ".join(map(str, challenge + row + out)))
    trace.write_text("\n".join(lines))
    lean = ROOT / "formal/lean"
    subprocess.run(["lake", "build", "Fastpq.CompositionEvaluation"], cwd=lean, check=True)
    result = subprocess.run(["lake", "env", "lean", "--run", "tools/FastpqCompositionReplay.lean",
                             str(trace)], cwd=lean, text=True, capture_output=True)
    assert result.returncode != 0
    assert "weighted row differs" in result.stdout + result.stderr
