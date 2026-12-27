"""Fixture and extraction checks for the offline Rust/Lean Norito replay."""

from hashlib import sha256
import importlib
from pathlib import Path
import re
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def replay(monkeypatch):
    """Load the replay driver from this checkout."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_norito_replay")


def test_production_sources(replay):
    """Every DTO and its derives come from the actual Rust owner."""
    source = replay.source()
    owner = (replay.BACKEND / "deep_proof.rs").read_text()
    dto = owner[owner.index("/// Sole canonical frame"):owner.index("/// Fixed-profile plans")]
    assert dto in source
    assert dto.count("NoritoSerialize, NoritoDeserialize") == 6
    assert "impl SerializePayload for GoldilocksFp4V1" in source
    for name in ("FriValues", "FastpqCommitmentV1", "RowValues"):
        assert f"impl norito::core::SerializePayload for {name}" in source
        assert f"impl<'de> norito::core::DeserializePayload<'de> for {name}" in source


def test_header_digest(replay):
    """Check the schema bytes independently from the actual frame identity."""
    source = replay.source()
    identity = re.search(r'frame = "([^"]+)"', source)[1]
    domain = b"norito:v1:type-name\x00"
    digest = sha256(domain + identity.encode()).digest()[:16]
    assert digest.hex() == replay.SCHEMA
    lean = (ROOT / "formal/lean/Fastpq/Security/NoritoProof.lean").read_text()
    declared = re.search(r"def schema : Bytes :=\s*\[([0-9,]+)\]", lean)[1]
    assert bytes(map(int, declared.split(","))) == digest


@pytest.mark.parametrize("text", ["absent", "start end start end", "start unterminated"])
def test_incomplete_section(replay, text):
    """Missing, duplicated or incomplete source blocks must stop extraction."""
    with pytest.raises(ValueError):
        replay.section(text, "start", "end")


@pytest.mark.parametrize("mutation", ["schema", "size", "none"])
def test_isolated_driver(replay, mutation, monkeypatch, tmp_path):
    """Only a complete frame with the registered schema reaches the Lean replay."""
    seen = []

    def invoke(args, **kwargs):
        assert kwargs["check"]
        seen.append(args[0])
        if args[0] == "cargo":
            assert "--offline" in args
            assert args[args.index("--target-dir") + 1] == str(tmp_path / "target")
            wire = bytearray(500084)
            wire[6:22] = bytes.fromhex(replay.SCHEMA)
            if mutation == "schema":
                wire[6] ^= 1
            if mutation == "size":
                wire.pop()
            Path(args[-2]).write_bytes(wire)
            Path(args[-1]).write_text("1360572 6182")
        if args[:3] == ["lake", "env", "lean"]:
            assert args[-2:] == [str(tmp_path / "proof.bin"), str(tmp_path / "usage.txt")]

    monkeypatch.setattr(replay.subprocess, "run", invoke)
    monkeypatch.setattr(sys, "argv", ["fastpq_norito_replay.py", "--work", str(tmp_path)])
    if mutation == "none":
        replay.main()
        assert seen == ["cargo", "lake", "lake"]
    else:
        with pytest.raises(ValueError, match="schema or extent"):
            replay.main()
        assert seen == ["cargo"]
