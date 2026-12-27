"""Check the production FASTPQ effect frame serializers against their Lean model."""

from importlib import import_module
import os
from pathlib import Path
import re
import shutil
import subprocess

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def replay(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return import_module("fastpq_effect_frame_replay")


def test_source_order(replay):
    """Pin the field order in both derives and the borrowed statement serializer."""
    source = replay.source()
    effects = (replay.SRC / "gadgets/public_transfer_statement/execution_effect.rs").read_text()
    batch = (replay.BACKEND / "compact_execution_effect_batch.rs").read_text()
    for owner, start, end in (
        (effects, "pub struct SourceExecutionEffectStatement<'a>", "impl<'a> SourceExecution"),
        (effects, "struct TransitionSequence<'a>", "/// Local materialization"),
        (batch, "struct Field<'a, T>", "/// Actual complete-effect"),
    ):
        begin = owner.index(start)
        assert owner[begin:owner.index(end, begin)] in source
    for name, fields in (
        ("SourceExecutionEffectStatement", ["public_inputs", "ordering_hash", "transitions", "effects"]),
        ("BoundBatchContext", ["version", "segment_count", "source", "statement", "intermediate_roots"]),
        ("BoundSegmentContext", ["version", "segment_count", "ordinal", "batch_context"]),
    ):
        declaration = source.split(f"struct {name}<", 1)[1].split("}", 1)[0]
        assert re.findall(r"^\s*(\w+):", declaration, re.MULTILINE) == fields
    serializer = source.split("impl norito::SerializePayload for SourceExecutionEffectStatement", 1)[1]
    assert re.findall(r"self\.(\w+)", serializer.split("struct Field<", 1)[0]) == [
        "public_inputs", "ordering_hash", "transitions", "effects",
    ]
    assert source.count("#[derive(norito::SerializePayload, norito::NoritoSchema)]") == 2
    assert "write_element_sequence::<FastpqStateTransition, _>" in source
    assert "write_element_sequence::<[u8; 32], _>" in source


@pytest.mark.parametrize("reuse", [False, True])
def test_compile_frames(replay, tmp_path, monkeypatch, reuse):
    """Require offline compilation against the local codec with the reviewed lockfile."""
    work = tmp_path / "fixture"
    target = tmp_path / "warm" if reuse else None
    calls = []

    def run(args, *, cwd, env, check, timeout):
        calls.append(args)
        assert args == [
            "cargo", "run", "--offline", "--manifest-path", str(work / "Cargo.toml"),
            "--target-dir", str(target or work / "target"), "--", str(work),
        ]
        assert cwd == ROOT and check and timeout == 1200
        assert env["CARGO_INCREMENTAL"] == "0"
        assert (work / "Cargo.lock").read_bytes() == (ROOT / "Cargo.lock").read_bytes()
        assert str(ROOT / "crates/norito") in (work / "Cargo.toml").read_text()
        assert (work / "src/main.rs").read_text() == replay.source()

    monkeypatch.setattr(replay.subprocess, "run", run)
    replay.compile_frames(work, target)
    assert len(calls) == 1


def test_replay_and_changed_segment(replay, tmp_path, capfd):
    """Compare all eleven compiled frames, then require an exact mismatch location."""
    if not shutil.which("cargo") or not shutil.which("lake"):
        pytest.skip("requires cargo and lake")
    target = os.environ.get("CARGO_TARGET_DIR")
    replay.compile_frames(tmp_path, Path(target).resolve() if target else None)
    tags = []
    for n in (1, 2, 5):
        tags.append(f"batch-{n}")
        tags.extend(f"segment-{n}-{i}" for i in range(n))
    frames = {file.stem: file.read_bytes() for file in tmp_path.glob("*.bin")}
    assert len(frames) == 11 and frames.keys() == set(tags)
    for n in (1, 2, 5):
        segments = [frames[f"segment-{n}-{i}"] for i in range(n)]
        assert len(set(segments)) == n
        assert all(segment.endswith(frames[f"batch-{n}"]) for segment in segments)
    replay.replay(tmp_path)
    stdout = capfd.readouterr().out
    assert [line for line in stdout.splitlines() if line.startswith("Matched ")] == [
        f"Matched {tag}, {len(frames[tag])} bytes." for tag in tags
    ]

    tag = "segment-5-3"
    altered = bytearray(frames[tag])
    offset = len(altered) - 1
    altered[offset] ^= 1
    (tmp_path / f"{tag}.bin").write_bytes(altered)
    with pytest.raises(subprocess.CalledProcessError) as failure:
        replay.replay(tmp_path)
    assert failure.value.cmd[-2:] == ["tools/FastpqEffectFrameReplay.lean", str(tmp_path)]
    stdout, stderr = capfd.readouterr()
    assert f"{tag} differs at byte {offset}, Rust {len(altered)}, Lean {len(altered)}" in stdout + stderr
