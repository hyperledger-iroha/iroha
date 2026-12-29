"""Test the chronological Core tape comparison and its offline replay."""

import hashlib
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
        yield importlib.import_module("fastpq_tape_replay")


def tape(case):
    """Make small, independently chosen single-asset inputs with the three tape shapes."""
    token = "07" * 32
    definition = "864466531e4340948fd634bc17a83fdf"
    scope = "7" if case == "decimal" else "-"
    a = (token, "0401" + "77"*48, definition, scope)
    b = (token, "0401" + "88"*48, definition, scope)
    supply = (token, "-", definition, "supply")
    lifecycle = (token, "-", definition, "lifecycle")
    if case == "retire":
        entries = [("burn", a, supply, "123 3 123 3 0 0 123 3 0 0"),
                   ("retire", supply, lifecycle, "- - - - - - - - - -")]
    else:
        scale = 28 if case == "decimal" else 0
        entries = [
            ("transfer", a, b, f"1 {scale} 3 {scale} 2 {scale} 0 0 1 {scale}"),
            ("mint", a, supply, f"1 {scale} 2 {scale} 3 {scale} 3 {scale} 4 {scale}"),
            ("burn", a, supply, f"1 {scale} 3 {scale} 2 {scale} 4 {scale} 3 {scale}"),
            ("transfer", a, b, f"1 {scale} 2 {scale} 1 {scale} 1 {scale} 2 {scale}"),
        ]
    preimage = b"iroha:fastpq:v1:authority|" + (50).to_bytes(8, "little") + bytes.fromhex(a[1])
    digest = hashlib.blake2b(preimage, digest_size=32).digest()
    who = (digest[:-1] + bytes([digest[-1] | 1])).hex() if case == "core" else "11"*32
    return "".join("\t".join([str(i), op, who, "33"*32, *p, *q, *nums.split()]) + "\n"
                   for i, (op, p, q, nums) in enumerate(entries)).encode("ascii")


def test_known_norito_fields_and_row_order(replay):
    header = replay.frame(bytes(16), b"123456789")
    assert int.from_bytes(header[31:39], "little") == 0x995DC9BBDF1939FA
    # Rust's observed supply key and resulting zero-quantity leaf after the burn.
    key = replay.port(["a8786e9180bbed94bc77518e275d66507f66a6173f48ec5daa362b7c5d495df3",
                       "-", "864466531e4340948fd634bc17a83fdf", "supply"], "supply")
    digest = replay.marked(b"fastpq:execution-effects:v1:key|" + key)
    assert int.from_bytes(digest[:4], "little") == 2090249138
    assert replay.leaf(digest, 3, 0) == (
        "5fab0b75fea161bdf9bd08e93bfed993823bf0042d404657b4e52e62e1150387")
    for case, scale in (("core", 0), ("decimal", 28), ("retire", 3)):
        rows = [r.split("\t") for r in replay.expected_rows(case, tape(case)).decode().splitlines()]
        assert len(rows) == (4 if case == "retire" else 8)
        assert [int(r[2]) for r in rows] == list(range(len(rows)))
        assert [r[4] for r in rows] == sorted(r[4] for r in rows)
        assert {int(r[3]) for r in rows} == {0, 1, 2}
        assert all(len(r) == 12 and r[5] == r[6] for r in rows)
        if case == "retire":
            assert next(r for r in rows if r[:2] == ["1", "1"])[7:10] == ["0", "1", "0"]
            assert next(r for r in rows if r[:2] == ["1", "0"])[7:10] == ["3", "0", "0"]
        else:
            assert all(int(r[7]) == scale for r in rows)
            assert [r[0] for r in rows if r[1] == "0"] == ["0", "3", "1", "2"]


@pytest.mark.parametrize("case,field,replacement", [
    ("core", 0, "1"), ("core", 1, "burn"), ("core", 2, "00"*32),
    ("core", 2, "11"*32), ("core", 4, "00"*31 + "01"), ("core", 4, "22"*32),
    ("core", 4, "77"*32), ("core", 5, "ff"), ("core", 7, "7"),
    ("core", 12, "01"), ("core", 12, "0"), ("core", 13, "1"),
    ("core", 16, "4"), ("decimal", 12, "10"), ("retire", 11, "lifecycle"),
])
def test_reject_corrupt_input(replay, case, field, replacement):
    cells = tape(case).decode().split("\t")
    cells[field] = replacement
    with pytest.raises(ValueError):
        replay.expected_rows(case, "\t".join(cells).encode())


def test_reject_truncation_and_changed_history(replay):
    valid = tape("core")
    for data in (b"", valid[:-1], valid.replace(b"\n", b"\r\n"),
                 valid.replace(b"\t1\t0\t2\t0\t3\t0\t3\t0\t4\t0\n",
                               b"\t1\t0\t3\t0\t4\t0\t3\t0\t4\t0\n")):
        with pytest.raises(ValueError):
            replay.expected_rows("core", data)
    with pytest.raises(ValueError, match="retirement"):
        replay.expected_rows("retire", tape("retire").replace(b"\t-\n", b"\t0\n"))


def test_compiler_needs_one_library_for_every_crate(replay, tmp_path, monkeypatch):
    commands = []
    monkeypatch.setattr(replay, "build_output", commands.append)
    for name in replay.CRATES:
        (tmp_path / f"lib{name}-current.rlib").touch()
    replay.compile_probe(tmp_path, tmp_path / "probe")
    assert commands[0].count("--extern") == 6
    assert "-Dwarnings" in commands[0]
    (tmp_path / "libnorito-other.rlib").touch()
    with pytest.raises(ValueError, match="norito"):
        replay.compile_probe(tmp_path, tmp_path / "probe")


def test_live_then_offline_and_mismatches(replay, tmp_path, monkeypatch):
    calls = []
    fail = False

    def output(command, **opts):
        if command[0] == "lean":
            assert "--run" not in command
            source = Path(opts["env"]["FASTPQ_TAPE_INPUT"])
            case = source.name.split("-")[1]
            rows = replay.expected_rows(case, source.read_bytes())
            return rows[:-1] if fail and case == "retire" else rows
        case = command[4][2:] if len(command) == 5 else "core"
        calls.append(case)
        command[3].write_bytes(tape(case))
        return replay.expected_rows(case, tape(case))

    monkeypatch.setattr(replay, "compile_probe", lambda *_: None)
    monkeypatch.setattr(replay.subprocess, "check_output", output)
    out = tmp_path / "live"
    replay.compare(deps=tmp_path, frame_path=tmp_path, digest=tmp_path, output=out)
    assert calls == ["core", "decimal", "retire"]
    assert len(list(out.glob("*.tsv"))) == 6
    assert "Matched 20 prepared rows" in (out / "tape-comparison.log").read_text()
    replay.compare(fixtures=out)
    assert len(calls) == 3
    fail = True
    with pytest.raises(ValueError, match="retire Rust and Lean differ"):
        replay.compare(fixtures=out, output=tmp_path / "incomplete")
    assert not (tmp_path / "incomplete").exists()
    f = out / "tape-core-rows.tsv"
    f.write_bytes(f.read_bytes()[:-1])
    with pytest.raises(ValueError, match="typed input"):
        replay.compare(fixtures=out)
    f.unlink()
    with pytest.raises(FileNotFoundError):
        replay.compare(fixtures=out)


def test_cli(replay, tmp_path, monkeypatch):
    monkeypatch.setenv("LEAN_PATH", str(tmp_path))
    calls = []
    monkeypatch.setattr(replay, "compare", lambda **kw: calls.append(kw))
    for bad in ([], ["--deps", "d"], ["--fixtures", "f", "--digest", "g"],
                ["--deps", "d", "--fixtures", "f"]):
        monkeypatch.setattr(sys, "argv", ["tape", *bad])
        with pytest.raises(SystemExit):
            replay.main()
    monkeypatch.setattr(sys, "argv", ["tape", "--fixtures", "f"])
    replay.main()
    assert calls[0]["fixtures"] == Path("f")
    monkeypatch.setattr(sys, "argv", ["tape", "--deps", "d", "--frame", "a",
                                      "--digest", "b", "--output", "c"])
    replay.main()
    assert calls[1]["frame_path"] == Path("a") and calls[1]["output"] == Path("c")


def test_compiled_capture(replay, tmp_path):
    deps = os.getenv("FASTPQ_TAPE_DEPS") or os.getenv("FASTPQ_PORT_DEPS")
    frame = os.getenv("FASTPQ_TAPE_FRAME")
    digest = os.getenv("FASTPQ_TAPE_DIGEST")
    paths = os.getenv("LEAN_PATH", "").split(os.pathsep)
    if not (deps and frame and digest and any((Path(p) / "FastpqFundedAuthority.olean").is_file()
                                              for p in paths)):
        pytest.skip("requires the retained Core capture and both compiled implementations")
    out = tmp_path / "out"
    replay.compare(deps=Path(deps), frame_path=Path(frame), digest=Path(digest), output=out)
    replay.compare(fixtures=out)
    bad = tmp_path / "bad.digest"
    bad.write_bytes(b"0" * 64)
    with pytest.raises(subprocess.CalledProcessError):
        replay.compare(deps=Path(deps), frame_path=Path(frame), digest=bad)
