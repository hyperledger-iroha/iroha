"""Mutation checks for the opening-plan producer moves in the q77 arm64 fixture.

Set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE for the binary comparisons.
"""

from dataclasses import replace
import importlib
import os
from pathlib import Path
import struct
import sys

import pytest


@pytest.fixture(scope="module")
def moves():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_plan_moves")


@pytest.fixture(scope="module")
def paths():
    rlib, bundle = os.getenv("FASTPQ_TEST_RLIB"), os.getenv("FASTPQ_TEST_BUNDLE")
    if not rlib or not bundle:
        pytest.skip("set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE")
    return Path(rlib).resolve(), Path(bundle).resolve()


@pytest.fixture(scope="module")
def files(moves, paths):
    return moves.image.inner.native.object_bytes(paths[0]), paths[1].read_bytes()


@pytest.fixture(scope="module")
def parsed(moves, files):
    obj, linked = files
    text, symbols, calls = moves.image.inner.native.text_section(obj)
    image = moves.image.inner.link.linked(linked)
    return text, symbols, calls, image, moves.records(obj), moves.targets(obj, linked, symbols, image)


@pytest.fixture
def private(moves, parsed, monkeypatch):
    """Keep each test independent of all earlier in-memory mutations."""
    code, symbols, calls, live, rows, ids = parsed
    new = replace(live, text=bytearray(live.text), local=dict(live.local), stubs=dict(live.stubs))
    obj = bytearray(code), dict(symbols), dict(calls)
    monkeypatch.setattr(moves.image.inner.native, "text_section", lambda _: obj)
    monkeypatch.setattr(moves.image.inner.link, "linked", lambda _: new)
    monkeypatch.setattr(moves, "records", lambda _: rows)
    monkeypatch.setattr(moves, "targets", lambda *_: ids)
    return *obj, new


def test_layout(moves):
    assert len(moves.OWNERS) == 14
    assert len(moves.WINDOWS) == 33
    assert sum(n for _, _, _, n in moves.WINDOWS) == 422
    assert len(set(moves.LABELS.values())) == len(moves.LABELS) == 27
    assert moves.LABELS[0x3BE380] == "_memcpy"
    assert "14MultiproofPlan3new" in moves.LABELS[0x1E6050]
    assert "12OpeningPlans3new" in moves.LABELS[0x19B8EC]
    assert "18try_from_fn_erased" in moves.LABELS[0x847A4]
    for _, _, base, n, windows in moves.OWNERS:
        assert base in moves.LABELS
        assert all(0 <= start < end <= n for start, end in windows)
        assert all(a[1] <= b[0] for a, b in zip(windows, windows[1:]))


def test_cli(moves, paths, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_plan_moves.py", "--check", *map(str, paths)])
    moves.main()
    assert "422 instructions with 36 calls in 33 opening-plan windows across 14 routines" in capsys.readouterr().out


@pytest.mark.parametrize(("addr", "index"), [
    (0x19B8EC, 182), (0x241A00, 37), (0x1E6050, 818), (0x1E6050, 843),
    (0x180C4C, 22), (0x8F084, 8), (0x7EA30, 20), (0x847A4, 63),
    (0x847A4, 81), (0x14FCF8, 9), (0x180B74, 44), (0x36B834, 7),
    (0x36A810, 6), (0x34C364, 1), (0x364794, 37), (0x1997EC, 29),
])
def test_coherent_instruction_drift(moves, files, private, addr, index):
    """Changing the object and linked word together must still fail the Lean comparison."""
    text, symbols, _, image = private
    start = symbols[moves.LABELS[addr]]
    text[start + 4*index] ^= 1
    image.text[addr - image.base + 4*index] ^= 1
    with pytest.raises(ValueError, match="stale PlanObject"):
        moves.check(*files, moves.TARGET.read_text())


@pytest.mark.parametrize("mode", ["destination", "opcode", "addend", "callee", "missing", "raw"])
def test_plan_calls(moves, files, private, parsed, mode):
    text, _, calls, image = private
    src, dst = 0x1ED0F0 + 4*846, 0x1E6050 + 4*846 - image.base
    obj, linked = files
    assert calls[src] == "_memcpy"
    if mode == "destination":
        image.text[dst] ^= 1
    elif mode == "opcode":
        image.text[dst+3] ^= 0x80
    elif mode == "addend":
        text[src] ^= 1
    elif mode == "callee":
        calls[src] = moves.LABELS[0x241A00]
    elif mode == "missing":
        del calls[src]
    else:
        pos = parsed[4][src][0]
        obj = bytearray(obj)
        obj[pos+4] ^= 1
    with pytest.raises(ValueError, match="cleanup|PlanObject"):
        moves.check(obj, linked, moves.TARGET.read_text())


@pytest.mark.parametrize("mode", ["duplicate", "unaligned", "overlap", "kind", "table"])
def test_relocations(moves, files, parsed, mode):
    obj = bytearray(files[0])
    pos, _ = parsed[4][0x1ED0F0+4*846]
    if mode == "duplicate":
        obj[5733288:5733296] = obj[pos:pos+8]
    elif mode == "unaligned":
        obj[pos] ^= 1
    elif mode == "overlap":
        struct.pack_into("<II", obj, 5733288, 0x1ED0F0+4*802, 0x0F000000)
    elif mode == "kind":
        obj[pos+7] ^= 1
    else:
        obj[164] ^= 1
    with pytest.raises(ValueError, match="plan"):
        moves.records(obj)


@pytest.mark.parametrize("mode", ["alias", "extent", "stub", "duplicate", "tag", "symbol", "layout"])
def test_symbols(moves, files, parsed, mode):
    _, symbols, _, image, _, ids = parsed
    obj, linked = files
    live = replace(image, local=dict(image.local))
    index = 7309040+16*ids[moves.LABELS[0x1E6050]]
    if mode == "alias":
        live.local["other"] = 0x1E6050
    elif mode == "extent":
        live.local["other"] = 0x1E6054
    elif mode == "stub":
        linked = bytearray(linked)
        linked[8314312+4*((0x3BE380-3902940)//12)] ^= 1
    elif mode == "duplicate":
        obj = bytearray(obj)
        obj[7309040:7309044] = obj[index:index+4]
    elif mode == "tag":
        obj = bytearray(obj)
        obj[index+5] ^= 1
    elif mode == "symbol":
        linked = bytearray(linked)
        linked[linked.index(moves.LABELS[0x241A00].encode()+b"\0", 8329032)] ^= 1
    else:
        linked = bytearray(linked)
        linked[1408+8] ^= 1
    with pytest.raises(ValueError, match="plan"):
        moves.targets(obj, linked, symbols, live)


@pytest.mark.parametrize("marker", [
    "inductive Block where", "def target :", "def window :", "  | .ctor803 => ⟨",
    "  | .loop31 => ⟨", "  | .arrayTry33 => ⟨", "  | .index42 => ⟨", "0x94000000",
])
def test_proof_capture(moves, files, private, marker):
    source = moves.TARGET.read_text()
    assert marker in source
    with pytest.raises(ValueError, match="stale PlanObject"):
        moves.check(*files, source.replace(marker, "", 1))
