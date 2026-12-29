"""Check the funded execution-effect port comparison and its compiled producers."""

import importlib
import os
from pathlib import Path
import sys

import pytest


@pytest.fixture(scope="module")
def replay():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_port_replay")


@pytest.fixture
def small(replay, monkeypatch):
    """The global self-transfer has one key and an intermediate balance of twelve."""
    monkeypatch.setattr(replay, "CASES", ((0, 0),))
    monkeypatch.setattr(replay, "SCOPES", (None,))
    key = (replay.PREFIX.hex() +
           "4e5254300000ca4147fbcab867c70e9a44d28733bb9f008a00000000000000b24adc2d0cae6f4c02"
           "00000000840143200100010001000100010001000140010001800100010001000100010001000100"
           "212007" + "00"*30 + "013a32000000000000000401" + "00"*48 + "0400000000")
    header = "4e5254300000b43e7901f1828f3dd3dd2d14203dc38f006500000000000000"
    rows = []
    for i, word in enumerate((13, 12, 12, 13)):
        crc = "f6ec7b9b3b4806d8" if word == 13 else "1bcc0f0534694303"
        quantity = header + crc + f"0204000000005f04{word:02x}000000" + "0400000000"*18
        kh = bytes.fromhex("cccbd4bbdf9d7f07f1cde07edcf7a58017a682509cf61475adcae7c9577c0d7b")
        vh = replay.marked(b"fastpq:quantity:v1:smt:value|" + bytes.fromhex(quantity))
        leaf = replay.marked(b"fastpq:v1:smt:leaf|" + kh + vh)
        rows.append("\t".join(("0", "0", str(i//2), str(i%2), key, quantity, kh.hex(), vh.hex(),
                               "3151285196", "3151285196", leaf.hex(), "0", str(i//2))))
    return "\n".join(rows) + "\n"


def test_marker_and_extremes(replay):
    assert replay.marked(b"test").hex() == (
        "928b20366943e2afd11ebc0eae2e53a93bf177a4fcf35bcc64d503704e65e203")
    source, after, _, credit = replay.expected(255, 28)
    assert source - after == 10**28 == credit - 1
    assert source == ((1 << 511) - 1) * 10**28
    assert source >> (18 * 32)
    assert replay.expected(1, 0) == (1, 0, 0, 1)


def test_framing_and_integrity(replay, small):
    assert replay.validate(small, small) == 4
    fields = small.splitlines()[0].split("\t")
    assert replay.read_units(bytes.fromhex(fields[5])) == (0, 13)
    for column in range(13):
        changed = fields.copy()
        changed[column] = fields[column][:-1] + ("0" if fields[column][-1] != "0" else "1")
        bad = "\t".join(changed) + "\n" + small.split("\n", 1)[1]
        with pytest.raises(ValueError, match="differ"):
            replay.validate(small, bad)
        with pytest.raises(ValueError):
            replay.validate(bad, bad)
    with pytest.raises(ValueError, match="incomplete"):
        replay.validate("", "")
    with pytest.raises(ValueError, match="first-free"):
        wrong = small.replace("3151285196\t3151285196", "3151285196\t2")
        replay.validate(wrong, wrong)
    with pytest.raises(ValueError, match="malformed"):
        replay.read_units(bytes.fromhex(fields[5])[:-5])


def test_build_needs_unambiguous_libraries(replay, tmp_path, monkeypatch):
    for name in replay.CRATES:
        (tmp_path / f"lib{name}-current.rlib").touch()
    commands = []
    monkeypatch.setattr(replay, "build_output", commands.append)
    replay.compile_probe(tmp_path, tmp_path / "probe")
    assert commands[0].count("--extern") == len(replay.CRATES)
    (tmp_path / "libfastpq_prover-other.rlib").touch()
    with pytest.raises(ValueError, match="fastpq_prover"):
        replay.compile_probe(tmp_path, tmp_path / "probe")


def test_publish_only_after_comparison(replay, small, tmp_path, monkeypatch):
    monkeypatch.setattr(replay, "compile_probe", lambda *_: None)
    output = tmp_path / "out"
    values = iter((small, "", small, small))
    monkeypatch.setattr(replay.subprocess, "check_output", lambda *a, **kw: next(values))
    with pytest.raises(ValueError, match="differ"):
        replay.compare(tmp_path, output)
    assert not output.exists()
    replay.compare(tmp_path, output)
    assert (output / "port-rust.txt").read_text() == (output / "port-lean.txt").read_text() == small


def test_cli(replay, tmp_path, monkeypatch):
    calls = []
    monkeypatch.setenv("FASTPQ_PORT_DEPS", str(tmp_path))
    monkeypatch.setenv("LEAN_PATH", str(tmp_path))
    monkeypatch.setattr(replay, "compare", lambda *a: calls.append(a))
    monkeypatch.setattr(sys, "argv", ["replay"])
    replay.main()
    monkeypatch.setattr(sys, "argv", ["replay", "--deps", "dir", "--output", "out"])
    replay.main()
    assert calls == [(tmp_path, None), (Path("dir"), Path("out"))]


def test_compiled_ports(replay, tmp_path):
    deps = os.getenv("FASTPQ_PORT_DEPS")
    paths = os.getenv("LEAN_PATH", "").split(os.pathsep)
    modules = ("FastpqFundedStatement", "FastpqFundedRows")
    if not deps or not all(any((Path(p) / f"{m}.olean").is_file() for p in paths) for m in modules):
        pytest.skip("requires the compiled port models and current Rust libraries")
    replay.compare(Path(deps), tmp_path)
    rows = (tmp_path / "port-rust.txt").read_text().splitlines()
    assert len(rows) == 80
    assert (tmp_path / "port-lean.txt").read_text().splitlines() == rows
    assert len({line.split("\t")[4] for line in rows}) == 36
    assert {tuple(map(int, row.split("\t")[11:])) for row in rows} == {(0, 0), (0, 1), (1, 1)}
    assert "Matched 80 leaf values" in (tmp_path / "port-comparison.log").read_text()
