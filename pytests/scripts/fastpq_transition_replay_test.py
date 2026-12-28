"""Verify funded state-transition encodings, ordering and touched roots."""

import importlib
import os
from pathlib import Path
import subprocess
import sys

import pytest


@pytest.fixture(scope="module")
def replay():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_transition_replay")


@pytest.fixture(scope="module")
def journal():
    """Use the public four-effect entry and small tapes from the journal tests."""
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parent))
        yield importlib.import_module("fastpq_journal_replay_test")


OLD = "6bfa225d7aaa0e502fc72c3f37c31e91cadb8b737da1e7567e83766ce4bf7113"
NEW = "8c843398716391169a4b4595e2f7910a1539953ea2bdb0090e4fe084ad6d4751"
TXS = "a07801bed4660b2709c57287a9a2297fee86abe3cbde7fbfc51db5831dde31fd"
PUBLIC = ("\t".join(("00"*16, "5000000", OLD, NEW, "00"*32, TXS)) + "\n").encode("ascii")
INTERMEDIATE = [
    "4a504b614c16e9ef27be95cdee93624776ab26ad1eed717af01575a45e4cc949",
    "1f8e942bf40a24a2d0bdf93c2ac929ce5d60a29b05d9a550f063b055fa7882a1",
    "aeba7efc6d6668521041c5d9b434855cea7023dc8dfd3fa7b15e4d5281ba8b6b",
]


def test_core_known_vectors(replay, journal):
    trace = replay.expected_transitions("core", journal.sample(), journal.CONTEXT, PUBLIC)
    rows = [r.split("\t") for r in trace.decode().splitlines()]
    assert [r[0] for r in rows] == (["public"] + ["transition"]*8
                                   + ["sequence", "intermediate", "statement"])
    assert [int(r[1]) for r in rows[1:-3]] == list(range(8))
    assert [len(bytes.fromhex(rows[i][1])) for i in (0, -3, -1)] == [158, 4164, 5877]
    assert [len(bytes.fromhex(r[2])) for r in rows[1:-3]] == [468, 468] + [534]*6
    assert rows[-3][-1] == "fab1c0208ea98722250d2e3427b687119396875decff4db54f5358474247e7c1"
    assert rows[-2][1:] == INTERMEDIATE
    assert rows[-1][-1] == "24815251304e4d2a398c5d20c0e4ac2200a32f362fd5af502b8d8ccdcfc713c5"
    for row in rows:
        if row[0] == "intermediate":
            continue
        i = 2 if row[0] == "transition" else 1
        assert row[i+1][80:] == row[i]


def test_quantity_and_discriminants(replay, journal):
    value = replay.units(28, 2**600 + 1)
    assert len(value) == 141
    assert value[40:46] == bytes.fromhex("041c0000005f")
    assert value[46:51] == bytes.fromhex("0401000000")
    assert value[-5:] == bytes.fromhex("0400000001")
    tags = set()
    for case in replay.CASES:
        rows = replay.expected_rows(case, journal.sample(case)).decode().splitlines()
        for line in rows:
            row = line.split("\t")
            op = replay.CASES[case][int(row[0])]
            body = replay.transition(op, row)
            assert body[-5] == 4
            tags.add((op, int.from_bytes(body[-4:], "little")))
    assert tags == {("transfer", 32), ("mint", 33), ("burn", 34), ("retire", 37)}


def test_repeated_paths_require_chronology(replay, journal):
    ordered = replay.expected_rows("core", journal.sample()).decode().splitlines()
    rows = [line.split("\t") for line in reversed(ordered)]
    assert [x.hex() for x in replay.roots(rows)] == [OLD, *INTERMEDIATE, NEW]
    with pytest.raises(ValueError, match="incomplete"):
        replay.roots(rows[:-1])
    with pytest.raises(ValueError, match="port"):
        replay.roots([rows[0], *rows[:-1]])
    last = next(row for row in rows if row[:2] == ["3", "0"])
    last[10] = "11"*32
    with pytest.raises(ValueError, match="chronological"):
        replay.roots(rows)
    with pytest.raises(ValueError, match="nonempty"):
        replay.roots([])


@pytest.mark.parametrize("index,wrong", [
    (0, "11"*16), (1, "5000001"), (2, NEW), (3, OLD), (4, "00"*31), (5, TXS.upper()),
])
def test_reject_invalid_public_inputs(replay, journal, index, wrong):
    columns = PUBLIC.decode().strip().split("\t")
    columns[index] = wrong
    with pytest.raises(ValueError):
        replay.expected_transitions("core", journal.sample(), journal.CONTEXT,
                                    ("\t".join(columns) + "\n").encode("ascii"))


def test_public_context_does_not_reorder_rows(replay, journal):
    for invalid in (PUBLIC[:-1], PUBLIC + PUBLIC, PUBLIC.replace(b"\n", b"\r\n")):
        with pytest.raises(ValueError):
            replay.public_body(invalid, journal.CONTEXT, [])
    first = replay.expected_transitions("core", journal.sample(), journal.CONTEXT, PUBLIC)
    changed = PUBLIC.replace(TXS.encode(), b"11"*32)
    second = replay.expected_transitions("core", journal.sample(), journal.CONTEXT, changed)
    a, b = first.splitlines(), second.splitlines()
    assert a[0] != b[0] and a[1:-1] == b[1:-1]
    assert a[-1].split(b"\t")[-1] != b[-1].split(b"\t")[-1]


def test_library_selection(replay, tmp_path, monkeypatch):
    commands = []
    monkeypatch.setattr(replay, "build_output", commands.append)
    for name in replay.CRATES:
        (tmp_path / f"lib{name}-current.rlib").touch()
    replay.compile_probe(tmp_path, tmp_path / "oracle")
    assert commands[0].count("--extern") == 6
    assert "-Dwarnings" in commands[0]
    assert any(s.endswith("FastpqTransitionOracle.rs") for s in commands[0])
    (tmp_path / "libnorito-other.rlib").touch()
    with pytest.raises(ValueError, match="norito"):
        replay.compile_probe(tmp_path, tmp_path / "oracle")


def test_live_and_offline(replay, journal, tmp_path, monkeypatch):
    calls = []
    fail = False

    def output(cmd, **opts):
        if cmd[0] == "lean":
            assert cmd[-1].endswith("FastpqTransitionReplay.lean") and "--run" not in cmd
            env = opts["env"]
            case = env["FASTPQ_TAPE_CASE"]
            paths = ["FASTPQ_TAPE_INPUT", "FASTPQ_JOURNAL_CONTEXT", "FASTPQ_TRANSITION_PUBLIC"]
            rows = replay.expected_transitions(case, *(Path(env[k]).read_bytes() for k in paths))
            return rows[:-1] if fail and case == "retire" else rows
        case = cmd[6][2:] if len(cmd) == 7 else "core"
        calls.append(case)
        data = journal.sample(case)
        rows = replay.expected_rows(case, data).decode().splitlines()
        first, *_, last = replay.roots([r.split("\t") for r in rows])
        public = PUBLIC.replace(OLD.encode(), first.hex().encode())
        public = public.replace(NEW.encode(), last.hex().encode())
        cmd[3].write_bytes(data)
        cmd[4].write_bytes(journal.CONTEXT)
        cmd[5].write_bytes(public)
        return replay.expected_transitions(case, data, journal.CONTEXT, public)

    monkeypatch.setattr(replay, "compile_probe", lambda *_: None)
    monkeypatch.setattr(replay.subprocess, "check_output", output)
    out = tmp_path / "out"
    replay.compare(deps=tmp_path, frame_path=tmp_path, digest=tmp_path, output=out)
    assert len(list(out.glob("*.tsv"))) == 12
    assert "Matched 20 transitions" in (out / "transition-comparison.log").read_text()
    replay.compare(fixtures=out)
    assert calls == ["core", "decimal", "retire"]
    fail = True
    with pytest.raises(ValueError, match="retire Rust and Lean differ"):
        replay.compare(fixtures=out, output=tmp_path / "failed")
    assert not (tmp_path / "failed").exists()
    fail = False
    prior = tmp_path / "prior"
    prior.mkdir()
    (prior / "journal-core-context.tsv").write_bytes(b"different")
    with pytest.raises(ValueError, match="existing replay"):
        replay.compare(fixtures=out, output=prior)
    assert not (prior / "transition-comparison.log").exists()
    saved = out / "transition-core-rows.tsv"
    saved.write_bytes(saved.read_bytes()[:-1])
    with pytest.raises(ValueError, match="typed input"):
        replay.compare(fixtures=out)


def test_cli(replay, tmp_path, monkeypatch):
    monkeypatch.setenv("LEAN_PATH", str(tmp_path))
    calls = []
    monkeypatch.setattr(replay, "compare", lambda **kw: calls.append(kw))
    for invalid in ([], ["--deps", "d"], ["--fixtures", "f", "--digest", "a"],
                    ["--deps", "d", "--fixtures", "f"]):
        monkeypatch.setattr(sys, "argv", ["transition", *invalid])
        with pytest.raises(SystemExit):
            replay.main()
    monkeypatch.setattr(sys, "argv", ["transition", "--fixtures", "f"])
    replay.main()
    assert calls[0]["fixtures"] == Path("f")
    monkeypatch.setattr(sys, "argv", ["transition", "--deps", "d", "--frame", "a",
                                      "--digest", "b", "--output", "c"])
    replay.main()
    assert calls[1]["digest"] == Path("b") and calls[1]["output"] == Path("c")


def test_compiled_capture(replay, tmp_path):
    deps = os.getenv("FASTPQ_TAPE_DEPS") or os.getenv("FASTPQ_PORT_DEPS")
    frame = os.getenv("FASTPQ_TAPE_FRAME")
    digest = os.getenv("FASTPQ_TAPE_DIGEST")
    paths = os.getenv("LEAN_PATH", "").split(os.pathsep)
    if not (deps and frame and digest and any((Path(p) / "FastpqTransitionRows.olean").is_file()
                                              for p in paths)):
        pytest.skip("requires retained Core capture and compiled Lean and Rust dependencies")
    out = tmp_path / "out"
    replay.compare(deps=Path(deps), frame_path=Path(frame), digest=Path(digest), output=out)
    replay.compare(fixtures=out)
    bad = tmp_path / "bad.digest"
    bad.write_bytes(b"0" * 64)
    with pytest.raises(subprocess.CalledProcessError):
        replay.compare(deps=Path(deps), frame_path=Path(frame), digest=bad)
