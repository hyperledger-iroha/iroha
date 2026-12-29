"""Mutation checks for the Phase::Complete assignment in the q77 arm64 fixture.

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
        yield importlib.import_module("fastpq_phase_image")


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
    assert len(moves.OWNERS) == 5
    assert len(moves.WINDOWS) == 10
    assert sum(n for _, _, _, n in moves.WINDOWS) == 124
    assert len(set(moves.LABELS.values())) == len(moves.LABELS) == 8
    assert moves.LABELS[0x3BE380] == "_memcpy"
    assert "10Transcript15challenge_owned" in moves.LABELS[0x32778]
    assert "deep_binding5Phase" in moves.LABELS[0x7A7F0]
    for _, _, base, n, windows in moves.OWNERS:
        assert base in moves.LABELS
        assert all(0 <= start < end <= n for start, end in windows)
        assert all(a[1] <= b[0] for a, b in zip(windows, windows[1:]))


def test_cli(moves, paths, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_phase_image.py", "--check", *map(str, paths)])
    moves.main()
    assert "124 instructions with 10 calls in 10 phase windows across 5 routines" in capsys.readouterr().out


@pytest.mark.parametrize(("addr", "index"), [
    (0xCB320, 583), (0xCC844, 582), (0x1E5EC4, 1), (0x32778, 23),
    (0x32778, 45), (0x32778, 236), (0x32778, 270), (0x32778, 271),
    (0x32778, 272), (0x32778, 287), (0x32778, 288), (0x32778, 289),
    (0x32778, 293), (0x32778, 306), (0x32778, 307), (0x32778, 308),
    (0x7A7F0, 10),
])
def test_coherent_instruction_drift(moves, files, private, addr, index):
    """Changing the object and linked word together must still fail the Lean comparison."""
    text, symbols, _, image = private
    start = symbols[moves.LABELS[addr]]
    text[start + 4*index] ^= 1
    image.text[addr - image.base + 4*index] ^= 1
    with pytest.raises(ValueError, match="stale PhaseImage"):
        moves.check(*files, moves.TARGET.read_text())


@pytest.mark.parametrize("mode", ["destination", "opcode", "addend", "callee", "missing", "raw"])
def test_phase_calls(moves, files, private, parsed, mode):
    text, _, calls, image = private
    src, dst = 0x323FC + 4*310, 0x32778 + 4*310 - image.base
    obj, linked = files
    assert calls[src] == "_memcpy"
    if mode == "destination":
        image.text[dst] ^= 1
    elif mode == "opcode":
        image.text[dst+3] ^= 0x80
    elif mode == "addend":
        text[src] ^= 1
    elif mode == "callee":
        calls[src] = moves.LABELS[0x1E5EC4]
    elif mode == "missing":
        del calls[src]
    else:
        pos = parsed[4][src][0]
        obj = bytearray(obj)
        obj[pos+4] ^= 1
    with pytest.raises(ValueError, match="cleanup|PhaseImage"):
        moves.check(obj, linked, moves.TARGET.read_text())


@pytest.mark.parametrize("mode", ["duplicate", "unaligned", "overlap", "kind", "table"])
def test_relocations(moves, files, parsed, mode):
    obj = bytearray(files[0])
    pos, _ = parsed[4][0x323FC+4*310]
    if mode == "duplicate":
        obj[5733288:5733296] = obj[pos:pos+8]
    elif mode == "unaligned":
        obj[pos] ^= 1
    elif mode == "overlap":
        struct.pack_into("<II", obj, 5733288, 0x323FC+4*305, 0x0F000000)
    elif mode == "kind":
        obj[pos+7] ^= 1
    else:
        obj[164] ^= 1
    with pytest.raises(ValueError, match="phase"):
        moves.records(obj)


@pytest.mark.parametrize("mode", ["alias", "extent", "stub", "duplicate", "tag", "symbol", "layout"])
def test_symbols(moves, files, parsed, mode):
    _, symbols, _, image, _, ids = parsed
    obj, linked = files
    live = replace(image, local=dict(image.local))
    index = 7309040+16*ids[moves.LABELS[0x32778]]
    if mode == "alias":
        live.local["other"] = 0x32778
    elif mode == "extent":
        live.local["other"] = 0x3277C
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
        linked[linked.index(moves.LABELS[0x1E5EC4].encode()+b"\0", 8329032)] ^= 1
    else:
        linked = bytearray(linked)
        linked[1408+8] ^= 1
    with pytest.raises(ValueError, match="phase"):
        moves.targets(obj, linked, symbols, live)


@pytest.mark.parametrize("marker", [
    "inductive Block where", "def target :", "def window :", "  | .phase287 => ⟨",
    "  | .phase306 => ⟨", "  | .drop0 => ⟨", "  | .wrap0 => ⟨", "0x94000000",
])
def test_proof_capture(moves, files, private, marker):
    source = moves.TARGET.read_text()
    assert marker in source
    with pytest.raises(ValueError, match="stale PhaseImage"):
        moves.check(*files, source.replace(marker, "", 1))
