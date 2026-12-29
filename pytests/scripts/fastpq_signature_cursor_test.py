"""Guard the compact signature corpus, reader comparison and policy projection."""

import importlib
import os
from pathlib import Path
import sys

import pytest


@pytest.fixture(scope="module")
def cursor():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_signature_cursor")


@pytest.fixture(scope="module")
def rows(cursor):
    return cursor.vectors(cursor.wire(cursor.FIXTURE.read_text()))


def test_lengths(cursor):
    assert cursor.compact(0) == b"\0"
    assert cursor.compact(127) == b"\x7f"
    assert cursor.compact(128) == b"\x80\x01"
    assert cursor.compact(2**64) == b"\x80" * 9 + b"\x02"
    with pytest.raises(ValueError, match="negative"):
        cursor.compact(-1)
    assert cursor.sequence(b"\0\xff") == b"\x02" + bytes(7) + b"\x01\0\x01\xff"
    assert cursor.wrap(bytes(136)) == b"\x88\x01" + bytes(136)


def test_corpus(rows):
    assert len(rows) == 3015
    assert len(set(rows.values())) == 3006
    inner = rows["i-transfer"][1]
    assert rows["t-transfer"] == ("T", b"\x88\x01" + inner)
    assert len(inner) == 136
    assert rows["i-empty-input"] == ("I", b"")
    assert rows["i-empty-payload"] == ("I", bytes(8))
    for i in range(136):
        assert rows[f"i-cut-{i}"] == ("I", inner[:i])
    for i in range(138):
        assert rows[f"t-outer-cut-{i}"] == ("T", rows["t-transfer"][1][:i])
    for i in (0, 32, 63):
        pos = 8 + 2 * i
        for n in range(256):
            assert rows[f"i-prefix-{i}-{n}"][1] == inner[:pos] + bytes([n]) + inner[pos + 1:]


@pytest.mark.parametrize("index", [0, 1, 3, 5, 8, 13, 139])
def test_reject_fixture_drift(cursor, index):
    tx = bytearray(cursor.wire(cursor.FIXTURE.read_text()))
    tx[index] ^= 1
    with pytest.raises(ValueError, match="signature field"):
        cursor.vectors(bytes(tx))


@pytest.mark.parametrize("row", [
    "", "other I 7 7", "x T 7 7", "x I 7", "x I 8 8", "x I 7 -",
    "x I 0 0", "x I - 7", "x I 7 7\nx I 7 7",
])
def test_bad_output(cursor, row):
    with pytest.raises(ValueError):
        cursor.validate({"x": ("I", cursor.sequence(b"\x07"))}, row)


def test_profile_is_separate(cursor):
    cases = {"x": ("T", cursor.wrap(cursor.sequence(b"\x07")))}
    cursor.validate(cases, "x T 7 -")
    with pytest.raises(ValueError, match="projection"):
        cursor.validate(cases, "x T 7 7")
    with pytest.raises(ValueError, match="refusal"):
        cursor.validate({"t-transfer": cases["x"]}, "t-transfer T - -")
    with pytest.raises(ValueError, match="decoded bytes"):
        cursor.validate({"x": ("I", cursor.sequence(b"\0"))}, "x I 0 0")


def test_missing_libraries(cursor, tmp_path):
    with pytest.raises(ValueError, match="expected one"):
        cursor.generate(tmp_path, tmp_path, {})


def test_disagreement_names_case(cursor, tmp_path, monkeypatch):
    cases = {"case": ("I", cursor.sequence(b"\x07"))}
    monkeypatch.setattr(cursor, "vectors", lambda _: cases)
    monkeypatch.setattr(cursor, "generate", lambda *_: "case I 7 7\n")
    monkeypatch.setattr(cursor.subprocess, "check_output", lambda *a, **kw: "case I - -\n")
    out = tmp_path / "out"
    with pytest.raises(ValueError, match="disagree at case"):
        cursor.compare(tmp_path, out)
    assert not out.exists()


def test_cli_deps(cursor, monkeypatch, tmp_path):
    calls = []
    monkeypatch.setenv("LEAN_PATH", str(tmp_path))
    monkeypatch.setenv("FASTPQ_REVEAL_DEPS", str(tmp_path))
    monkeypatch.setattr(cursor, "compare", lambda *args: calls.append(args))
    monkeypatch.setattr(sys, "argv", ["cursor"])
    cursor.main()
    monkeypatch.setattr(sys, "argv", ["cursor", "--deps", "explicit", "--output", "out"])
    cursor.main()
    assert calls == [(tmp_path, None), (Path("explicit"), Path("out"))]


def test_compiled_decoders(cursor, rows, tmp_path):
    if not (path := os.getenv("FASTPQ_REVEAL_DEPS")):
        pytest.skip("set FASTPQ_REVEAL_DEPS to the isolated build's debug/deps")
    result = cursor.generate(Path(path), tmp_path, rows)
    cursor.validate(rows, result)
    decoded = {}
    for line in result.splitlines():
        label, _, owner, observed = line.split()
        decoded[label] = owner, observed
    assert sum(x != "-" for k, (x, _) in decoded.items() if k.startswith("i-")) == 270
    assert sum(x != "-" for k, (x, _) in decoded.items() if k.startswith("t-")) == 271
    assert sum(y != "-" for k, (_, y) in decoded.items() if k.startswith("t-")) == 74
    for label in ("empty-input", "empty-payload", "zero-64", "dense", "fixed-elements",
                  "prefix-0-0", "prefix-32-long-1", "prefix-63-2", "cut-135"):
        assert decoded[f"i-{label}"] == decoded[f"t-{label}"] == ("-", "-")
    for n in (1, 59, 60, 63, 64, 65, 128, 1024):
        payload = ",".join(["0"] * (n - 1) + ["255"])
        assert decoded[f"i-last-{n}"] == (payload, payload)
        assert decoded[f"t-last-{n}"] == (payload, payload if n == 64 else "-")
