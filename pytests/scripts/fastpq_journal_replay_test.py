"""Check the retained effect-journal comparison, including its offline mode."""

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
        yield importlib.import_module("fastpq_journal_replay")


# Public projection of Core's four-effect test entry. The expected purpose
# digests, chain and final digest below come from the compiled Rust fixture.
NETWORK = "e88f7aff88ee19f9aff52dad19dab81be9ac960550dbe61bee94e2a0e0043a11"
ENTRY = "b6ef89f3ee6bbad9c709f7e56f6c60a4f8c542add86665de9a0fd18bd5128cff"
LANE = "80514c34d18b67cccd2a198edb24182854ee2e3b2a9d724fd4fcd581c9bece75"
CONTEXT = f"{NETWORK}\t2\t{ENTRY}\t0\t0\t{LANE}\t0\n".encode("ascii")
PURPOSES = (
    "3ac259bf0371a245cdec26a7b9d788577990c4cced78c99026976f12c0895c77",
    "211d9e94f54803abd70139590f6af646b084e83b2cd8c5dd87cc8596c4dfac03",
    "310d35861ee6fc21e03ab51319e7ac22847f8080320681e9ae7c14e8afbd68a1",
    "d1c7c9998d6cf2918a5cb15afe447f29d686492fcaa8c7e605afd78678b066c9",
)


def sample(case="core"):
    who = "5947c88bf7d6f221228b2e47d986cb1282fc8166260d9bde82fa85bada07f6f9"
    token = "a8786e9180bbed94bc77518e275d66507f66a6173f48ec5daa362b7c5d495df3"
    definition = "864466531e4340948fd634bc17a83fdf"
    scope = "7" if case == "decimal" else "-"
    left = (token, "0401f21f6f4663a7d5537360bbdab215f74258c9461b7ed284a678cf12e5f953"
                   "624d128951abaa77e534eafebe148a5c3745", definition, scope)
    right = (token, "04018f3254c9ee0cc6432fad3085555d1fc4a539d6520450821964d49b964a0c"
                    "8a2c9a59a502be9c2596ea8145402972ed9f", definition, scope)
    supply = (token, "-", definition, "supply")
    lifecycle = (token, "-", definition, "lifecycle")
    if case == "retire":
        items = [("burn", left, supply, "125 3 125 3 0 0 125 3 0 0"),
                 ("retire", supply, lifecycle, "- - - - - - - - - -")]
    elif case == "decimal":
        items = [("transfer", left, right, "1 28 3 28 2 28 0 0 1 28"),
                 ("mint", left, supply, "1 28 2 28 3 28 3 28 4 28"),
                 ("burn", left, supply, "1 28 3 28 2 28 4 28 3 28"),
                 ("transfer", left, right, "1 28 2 28 1 28 1 28 2 28")]
    else:
        items = [("transfer", left, right, "1 0 10 0 9 0 0 0 1 0"),
                 ("mint", left, supply, "5 0 9 0 14 0 10 0 15 0"),
                 ("burn", left, supply, "1 0 14 0 13 0 15 0 14 0"),
                 ("transfer", left, right, "2 0 13 0 11 0 1 0 3 0")]
    return "".join("\t".join((str(i), op, who, PURPOSES[i], *a, *b, *qty.split())) + "\n"
                   for i, (op, a, b, qty) in enumerate(items)).encode("ascii")


def test_core_known_vectors(replay):
    lines = [line.split("\t") for line in
             replay.expected_journal("core", sample(), CONTEXT).decode().splitlines()]
    assert [len(line) for line in lines] == [5, 6, 6, 6, 6, 4]
    assert [line[-1] for line in lines] == [
        "de8b160821c6af6ed0a3d2923e62bfe7cfa0af9a72585fb7e0f2872e9bad9f55",
        "5abd9973955a0bf5246aed61de64e8f7237ec6d1d8967da319c7208ae04b4479",
        "78818c90b9cf656bba8f7f8f4765694240ec0fe23c14e9e6c1c02f327b8de011",
        "67c6c92764b4ff1ebf6441b5e59c3eac05a76b570c38513fc134650101e2fe29",
        "3803cdfc437bc0a0f2918002a6e45cb81dce46541f742f21a5639991c007cc8b",
        "0355eb251e95caeb07d926a0ccabe6d20e58feb91df6e80814a06f2a247fefe7",
    ]
    assert len(bytes.fromhex(lines[-1][1])) == 1516
    for row in lines:
        index = 2 if row[0] == "effect" else 1
        assert row[index+1][80:] == row[index]


def test_ordinary_transfer_binds_original_amount_and_ids(replay):
    for i in (0, 3):
        row = sample().decode().splitlines()[i].split("\t")
        assert replay.direct_purpose(row).hex() == PURPOSES[i]
        for col, value in ((5, row[9]), (9, row[5]), (7, "7"), (11, "0"),
                           (10, "78"*16), (12, "3"), (13, "1")):
            changed = row.copy()
            changed[col] = value
            assert replay.direct_purpose(changed).hex() != PURPOSES[i]
        with pytest.raises(ValueError, match="authorization"):
            replay.expected_journal("core", sample().replace(PURPOSES[i].encode(), b"11"*32),
                                    CONTEXT)


def test_signed_mantissa_and_compact_field_sizes(replay):
    assert replay.field(bytes(127))[:1] == b"\x7f"
    assert replay.field(bytes(128))[:2] == b"\x80\x01"
    assert replay.quantity("0", "0").hex() == "04000000000400000000"
    assert replay.quantity("127", "0").hex() == "05010000007f0400000000"
    assert replay.quantity("128", "1").hex() == "060200000080000401000000"
    assert replay.quantity(str(2**511-1), "28")[1:5] == b"\x40\0\0\0"
    for n, s in (("0", "1"), ("10", "1"), ("1", "29"), (str(2**511), "0")):
        with pytest.raises(ValueError):
            replay.quantity(n, s)


@pytest.mark.parametrize("index,replacement", [
    (0, "12"*32), (1, "0"), (2, "11"), (3, "2"), (4, "-"), (4, str(2**32)),
    (5, "-"), (5, "44"*32), (6, "-1"), (6, str(2**64)),
])
def test_invalid_source(replay, index, replacement):
    columns = CONTEXT.decode().strip().split("\t")
    columns[index] = replacement
    with pytest.raises(ValueError):
        replay.context(("\t".join(columns) + "\n").encode())


def test_context_changes_source_digest_only(replay):
    for invalid in (CONTEXT[:-1], CONTEXT + CONTEXT, CONTEXT[:-1] + b"\r\n"):
        with pytest.raises(ValueError):
            replay.context(invalid)
    first = replay.expected_journal("core", sample(), CONTEXT).splitlines()
    route = CONTEXT.replace(f"0\t{LANE}".encode(), b"-\t-")
    second = replay.expected_journal("core", sample(), route).splitlines()
    assert first[0] != second[0]
    assert first[1:-1] == second[1:-1]
    assert first[-1].split(b"\t")[-1] != second[-1].split(b"\t")[-1]


def test_build_dependencies(replay, tmp_path, monkeypatch):
    cmds = []
    monkeypatch.setattr(replay, "build_output", cmds.append)
    for crate in replay.CRATES:
        (tmp_path / f"lib{crate}-build.rlib").touch()
    replay.compile_probe(tmp_path, tmp_path / "oracle")
    assert cmds[0].count("--extern") == 6
    assert any(s.endswith("FastpqJournalOracle.rs") for s in cmds[0])
    (tmp_path / "libnorito-other.rlib").touch()
    with pytest.raises(ValueError, match="norito"):
        replay.compile_probe(tmp_path, tmp_path / "oracle")


def test_live_and_saved_replays(replay, tmp_path, monkeypatch):
    calls = []
    fail = False

    def output(cmd, **opts):
        if cmd[0] == "lean":
            assert cmd[-1].endswith("FastpqJournalReplay.lean") and "--run" not in cmd
            env = opts["env"]
            case = env["FASTPQ_TAPE_CASE"]
            rows = replay.expected_journal(case, Path(env["FASTPQ_TAPE_INPUT"]).read_bytes(),
                                           Path(env["FASTPQ_JOURNAL_CONTEXT"]).read_bytes())
            return rows[:-1] if fail and case == "retire" else rows
        case = cmd[5][2:] if len(cmd) == 6 else "core"
        calls.append(case)
        cmd[3].write_bytes(sample(case))
        cmd[4].write_bytes(CONTEXT)
        return replay.expected_journal(case, sample(case), CONTEXT)

    monkeypatch.setattr(replay, "compile_probe", lambda *_: None)
    monkeypatch.setattr(replay.subprocess, "check_output", output)
    out = tmp_path / "live"
    replay.compare(deps=tmp_path, frame_path=tmp_path, digest=tmp_path, output=out)
    assert len(list(out.glob("*.tsv"))) == 9
    assert "Matched 10 effects" in (out / "journal-comparison.log").read_text()
    replay.compare(fixtures=out)
    assert calls == ["core", "decimal", "retire"]
    fail = True
    with pytest.raises(ValueError, match="retire Rust and Lean differ"):
        replay.compare(fixtures=out, output=tmp_path / "failed")
    assert not (tmp_path / "failed").exists()
    fail = False
    prior = tmp_path / "prior"
    prior.mkdir()
    (prior / "tape-decimal-input.tsv").write_bytes(b"different")
    with pytest.raises(ValueError, match="existing tape replay"):
        replay.compare(fixtures=out, output=prior)
    assert not (prior / "journal-comparison.log").exists()
    saved = out / "journal-core-rows.tsv"
    saved.write_bytes(saved.read_bytes()[:-1])
    with pytest.raises(ValueError, match="typed input"):
        replay.compare(fixtures=out)


def test_cli(replay, tmp_path, monkeypatch):
    monkeypatch.setenv("LEAN_PATH", str(tmp_path))
    calls = []
    monkeypatch.setattr(replay, "compare", lambda **kw: calls.append(kw))
    for invalid in ([], ["--deps", "d"], ["--fixtures", "f", "--frame", "a"],
                    ["--deps", "d", "--fixtures", "f"]):
        monkeypatch.setattr(sys, "argv", ["journal", *invalid])
        with pytest.raises(SystemExit):
            replay.main()
    monkeypatch.setattr(sys, "argv", ["journal", "--fixtures", "f"])
    replay.main()
    assert calls[0]["fixtures"] == Path("f")
    monkeypatch.setattr(sys, "argv", ["journal", "--deps", "d", "--frame", "a",
                                      "--digest", "b", "--output", "c"])
    replay.main()
    assert calls[1]["digest"] == Path("b") and calls[1]["output"] == Path("c")


def test_compiled_capture(replay, tmp_path):
    deps = os.getenv("FASTPQ_TAPE_DEPS") or os.getenv("FASTPQ_PORT_DEPS")
    frame = os.getenv("FASTPQ_TAPE_FRAME")
    digest = os.getenv("FASTPQ_TAPE_DIGEST")
    paths = os.getenv("LEAN_PATH", "").split(os.pathsep)
    if not (deps and frame and digest and any((Path(p) / "FastpqEffectJournal.olean").is_file()
                                              for p in paths)):
        pytest.skip("requires retained Core capture and compiled Lean and Rust dependencies")
    out = tmp_path / "out"
    replay.compare(deps=Path(deps), frame_path=Path(frame), digest=Path(digest), output=out)
    replay.compare(fixtures=out)
    bad = tmp_path / "bad.digest"
    bad.write_bytes(b"0" * 64)
    with pytest.raises(subprocess.CalledProcessError):
        replay.compare(deps=Path(deps), frame_path=Path(frame), digest=bad)
