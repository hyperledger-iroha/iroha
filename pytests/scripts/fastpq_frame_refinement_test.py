"""Correspondence checks for the typed compact frame owner."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def frames(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_frame_refinement")


def test_commands(frames, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_frame_refinement.py", "--check"])
    frames.main()
    assert "Matched q77 leaf" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_frame_refinement.py", "--print"])
    frames.main()
    result = capsys.readouterr().out
    assert result.startswith("def domain")
    assert result in frames.LEAN.read_text(encoding="utf-8")


@pytest.mark.parametrize(("source", "replacement", "rule"), [
    ("Ok((1, 0, LDE_ROWS", "Ok((13, 0, LDE_ROWS", ".row => (13,0)"),
    ("Ok((3, 0, LDE_ROWS", "Ok((23, 0, LDE_ROWS", ".pair => (23,0)"),
    ("Ok((4, round,", "Ok((14, round,", ".fri j => (14,j.val)"),
    ("Ok((4, 5, 1,", "Ok((4, 6, 1,", ".terminal => (4,6)"),
    ("5,\n            0,\n            0,\n            0,\n            Digest::BYTES",
     "15, 0, 0, 0, Digest::BYTES", ".ood => (15,0)"),
    ("4,\n            0,\n            round.0,", "7, 0, round.0,", "ctx,7,0,r,0,0,extent r"),
])
def test_tag_projection(frames, source, replacement, rule):
    files = frames.sources()
    path = "deep_binding.rs"
    assert source in files[path]
    files[path] = files[path].replace(source, replacement)
    assert rule in frames.translate(files)
    with pytest.raises(ValueError, match="frame fields differ"):
        frames.check(files, frames.LEAN.read_text(encoding="utf-8"))


@pytest.mark.parametrize(("key", "before", "after"), [
    ("schema", "position: u32,", "position: u64,"),
    ("constructor", "kind,\n            oracle,", "kind: oracle, oracle: kind,"),
    ("digest", "const BYTES: usize = 32", "const BYTES: usize = 31"),
    ("digest", "into_bytes(self) -> [u8; Self::BYTES] {\n        self.0",
     "into_bytes(self) -> [u8; Self::BYTES] {\n        [0; Self::BYTES]"),
    ("hash_parent", "left != right", "left == right"),
    ("hash_parent", "Two(&left.into_bytes(), &right.into_bytes())",
     "Two(&right.into_bytes(), &left.into_bytes())"),
    ("frame", "index as usize >= leaves", "index as usize > leaves"),
    ("owned", "One(&predecessor)", "One(&[])"),
    ("chain", "Two(tape, &root.into_bytes())", "Two(&[], &root.into_bytes())"),
    ("shape", "FRI_LENGTHS[i + 1]", "FRI_LENGTHS[i]"),
])
def test_unsupported_owner(frames, key, before, after):
    files = frames.sources()
    path = frames.FUNCTIONS[key][0]
    assert before in files[path]
    files[path] = files[path].replace(before, after)
    with pytest.raises(ValueError):
        frames.translate(files)


def test_stale_projection(frames):
    lean = frames.LEAN.read_text(encoding="utf-8")
    for bad in (lean.replace("32,[a,b]", "32,[b,a]"), lean + frames.BEGIN):
        with pytest.raises(ValueError):
            frames.check(frames.sources(), bad)
