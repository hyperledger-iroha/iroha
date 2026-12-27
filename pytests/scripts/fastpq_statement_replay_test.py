"""Source and negative controls for the q77 statement, context and prefix replay."""

import importlib
from pathlib import Path
import re
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def replay(monkeypatch):
    """Use the driver and reference implementation in this checkout."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_statement_replay")


def test_source(replay):
    """The replay retains the typed production helpers and all four derives."""
    source = replay.source()
    owner = (replay.BACKEND / "compact_transfer_air.rs").read_text()
    binding = (replay.BACKEND / "deep_binding.rs").read_text()
    framing = (replay.BACKEND / "compact_sha3.rs").read_text()
    assert owner[owner.index("fn digest_bytes("):owner.index("/// Complete fixed one-delta relation")] in source
    assert binding[binding.index("    fn encode_statement_context("):binding.index("    /// Retained shared")] in source
    assert framing[framing.index("    pub(super) fn new(bytes:"):framing.index("    /// Prefix with another")] in source
    assert "let encoded = norito::encode_canonical(prefix)?.into_boxed_slice();" in source
    assert source.count("#[derive(NoritoSerialize, norito::NoritoSchema)]") == 4
    assert "old_leaf: [u8; 32]" in source
    assert "fri_degrees: FRI_DEGREES.map(fixed_u32)" in source


@pytest.mark.parametrize("text", ["", "const N: u8 = 1;\nconst N: u8 = 2;"])
def test_unresolved_constant(replay, text):
    with pytest.raises(ValueError, match="one constant"):
        replay.constant(text, "N")


@pytest.mark.parametrize("text", ["", '::Foo" ::Foo"', '#[derive(X)] ::Foo"'])
def test_unresolved_dto(replay, text):
    with pytest.raises(ValueError):
        replay.dto(text, "Foo", "end")


def test_profile_change(replay, monkeypatch):
    """The shared profile input is checked independently of both encoders."""
    monkeypatch.setattr(replay.reference, "encode_profile", lambda *_: bytes(3871))
    with pytest.raises(ValueError, match="known answer"):
        replay.descriptor()


@pytest.mark.parametrize("changed", ["context", "prefix", None])
def test_replay_driver(replay, tmp_path, monkeypatch, changed):
    """Only complete frames that match the profile reach the Lean checker."""
    profile, inputs, raw = replay.descriptor()
    identity = re.search(r'const IDENTITY: &str =\s*"([^"]+)"', replay.source())[1]
    work = tmp_path / "fixture"
    target = tmp_path / "warm-target"
    seen = []

    def invoke(args, **kwargs):
        assert kwargs["check"]
        seen.append(args[0])
        if args[0] == "cargo":
            assert "--offline" in args
            assert args[args.index("--target-dir") + 1] == str(target)
            assert (work / "profile.bin").read_bytes() == raw
            for tag in replay.CASES:
                payload = tag.encode()
                (work / f"{tag}-statement.bin").write_bytes(payload)
                frames = replay.reference.TranscriptModel(
                    profile, inputs["catalog"], identity, inputs["layout"], payload)
                for stage in ("context", "prefix"):
                    data = bytearray(getattr(frames, stage))
                    if changed == stage and tag == "long":
                        data[-1] ^= 1
                    (work / f"{tag}-{stage}.bin").write_bytes(data)
        if args[:3] == ["lake", "env", "lean"]:
            assert args[-2:] == ["tools/FastpqStatementReplay.lean", str(work)]

    monkeypatch.setattr(replay.subprocess, "run", invoke)
    monkeypatch.setattr(sys, "argv", ["replay", "--work", str(work), "--target-dir", str(target)])
    if changed is None:
        replay.main()
        assert seen == ["cargo", "lake", "lake"]
    else:
        with pytest.raises(ValueError, match=f"long {changed} differs"):
            replay.main()
        assert seen == ["cargo"]
