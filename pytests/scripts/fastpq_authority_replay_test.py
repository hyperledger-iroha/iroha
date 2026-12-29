"""Check authority wire fixtures, failures and the paired Rust and Lean readers."""

import importlib
import os
from pathlib import Path
import sys

import pytest


@pytest.fixture(scope="module")
def replay():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_authority_replay")


@pytest.fixture(scope="module")
def cases(replay):
    return replay.vectors(replay.wire(replay.FIXTURE.read_text()))


def test_exact_framing_and_corpus(replay, cases):
    assert replay.counted(b"x") == b"\1" + bytes(7) + b"x"
    assert replay.single(b"abc", 2) == bytes(4) + b"\4\2\0\0\0\x0b" + replay.counted(b"abc")
    assert len(cases) == 2370
    assert len(set(cases.values())) == 2359
    tx = cases["payment"].raw
    assert cases["A-transfer"].raw == tx[182:240]
    assert cases["W-transfer"].raw == tx[557:]
    for kind, size in (("A", 58), ("W", 50)):
        data = cases[f"{kind}-transfer"].raw
        for n in range(size):
            assert cases[f"{kind}-cut-{n}"].raw == data[:n]
    for h in range(256):
        for c in (0, 1, 255):
            assert cases[f"A-header-{h}-{c}"].raw[8:10] == bytes([h, c])
    for h in (4, 12, 20):
        assert all(f"A-header-{h}-{c}" in cases for c in range(256))


@pytest.mark.parametrize("index", [0, 181, 182, 190, 191, 556, 557, 561, 567])
def test_fixture_drift(replay, cases, index):
    changed = bytearray(cases["payment"].raw)
    changed[index] ^= 1
    with pytest.raises(ValueError, match="unexpected authority"):
        replay.vectors(bytes(changed))


def test_validate_observations(replay, cases):
    demo = {"A-transfer": cases["A-transfer"]}
    account = ",".join(map(str, demo["A-transfer"].raw[8:]))
    valid = f"A-transfer A 50 50 {account}"
    replay.validate(demo, valid)
    for bad in ("", valid + "\n" + valid, valid.replace("A-transfer", "X"),
                valid.replace("50 50", "50 49"), valid.replace("50 50", "50 3000"),
                "A-transfer A 50 50 -", "A-transfer A 50 50 1"):
        with pytest.raises(ValueError):
            replay.validate(demo, bad)
    with pytest.raises(ValueError, match="wrong bound"):
        replay.validate({"payment": cases["payment"]}, "payment T - - 4,1")


def test_missing_libraries(replay, tmp_path):
    with pytest.raises(ValueError, match="expected one"):
        replay.generate(tmp_path, tmp_path, {})


def test_disagreement_never_publishes_a_row(replay, monkeypatch, tmp_path):
    monkeypatch.setattr(replay, "vectors", lambda _: {"demo": replay.Case("A", b"")})
    monkeypatch.setattr(replay, "generate", lambda *_: "demo A 0 0 -\n")
    monkeypatch.setattr(replay.subprocess, "check_output", lambda *a, **kw: "demo A 1 0 -\n")
    path = tmp_path / "rows"
    with pytest.raises(ValueError, match="mismatch at demo"):
        replay.compare(tmp_path, path)
    assert not path.exists()


def test_cli(replay, monkeypatch, tmp_path):
    seen = []
    monkeypatch.setenv("LEAN_PATH", str(tmp_path))
    monkeypatch.setenv("FASTPQ_REVEAL_DEPS", str(tmp_path))
    monkeypatch.setattr(replay, "compare", lambda *args: seen.append(args))
    monkeypatch.setattr(sys, "argv", ["replay"])
    replay.main()
    monkeypatch.setattr(sys, "argv", ["replay", "--deps", "other", "--output", "out"])
    replay.main()
    assert seen == [(tmp_path, None), (Path("other"), Path("out"))]


def test_compiled_authorities(replay, tmp_path):
    deps = os.getenv("FASTPQ_REVEAL_DEPS")
    paths = os.getenv("LEAN_PATH", "").split(os.pathsep)
    if not deps or not all(any((Path(p) / f"Fastpq{mod}.olean").is_file() for p in paths)
                           for mod in ("AccountSlice", "WitnessCharge")):
        pytest.skip("set FASTPQ_REVEAL_DEPS and the compiled payment LEAN_PATH")
    out = tmp_path / "result"
    replay.compare(Path(deps), out)
    rows = {k: (e, a, v) for k, _, e, a, v in map(str.split, out.read_text().splitlines())}
    account, key = rows["A-transfer"][2], rows["W-transfer"][2]
    assert rows["payment"] == ("-", "-", account + "," + key)
    assert rows["A-depth-0"] == rows["A-field-0"] == ("50", "50", account)
    assert rows["A-sequence-49"] == rows["A-elements-49"] == ("0", "0", "-")
    assert rows["A-allocated-49"] == ("50", "0", "-")
    for h in (4, 12, 20):
        for curve in range(256):
            assert (rows[f"A-header-{h}-{curve}"][2] != "-") == ((h == 4) == (curve != 0))
    assert rows["W-depth-0"] == rows["W-field-39"] == ("0", "0", "-")
    assert rows["W-depth-1"] == rows["W-field-40"] == ("32", "64", key)
    assert rows["W-allocated-31"] == ("32", "0", "-")
    assert rows["W-allocated-32"] == rows["W-allocated-63"] == ("32", "32", "-")
    assert rows["W-allocated-64"] == ("32", "64", key)
    assert rows["W-key-extra"] == rows["W-tail-0"] == ("32", "64", "-")
    assert rows["W-key-short"] == ("32", "32", "-")
    assert rows["W-count-31"] == ("31", "62", "-")
    assert rows["W-count-33"] == ("33", "33", "-")
    assert rows["W-size-33"] == ("33", "66", "-")
    assert rows["W-alg-1"] == ("32", "64", "-")
    assert rows["W-alg-13"] == ("0", "0", "-")
    # Key validity is checked by admission, after wire decoding.
    assert rows["W-zero-key"] == ("32", "64", ",".join(["0"] * 32))
