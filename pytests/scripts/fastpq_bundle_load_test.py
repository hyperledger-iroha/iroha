"""Mutation checks for the file-backed bundle entry in the q77 arm64 fixture.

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
        yield importlib.import_module("fastpq_bundle_load")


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
    monkeypatch.setattr(moves, "mapping", lambda *_: "def commands : Records")
    return *obj, new


def test_layout(moves):
    assert len(moves.OWNERS) == 2
    assert len(moves.WINDOWS) == 8
    assert sum(n for _, _, _, n in moves.WINDOWS) == 138
    assert len(set(moves.LABELS.values())) == len(moves.LABELS) == 9
    assert moves.LABELS[0x3BE380] == "_memcpy"
    assert "verify_frame_committed" in moves.LABELS[0x24FD4]
    assert "verify_frame_committed" in moves.LABELS[0x2504C]
    for _, _, base, n, windows in moves.OWNERS:
        assert base in moves.LABELS
        assert all(0 <= start < end <= n for start, end in windows)
        assert all(a[1] <= b[0] for a, b in zip(windows, windows[1:]))


def test_cli(moves, paths, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_bundle_load.py", "--check", *map(str, paths)])
    moves.main()
    assert "138 instructions with 14 calls in 8 caller windows across 2 routines" in capsys.readouterr().out


@pytest.mark.parametrize(("addr", "index"), [
    (0x167ABC, 8), (0x167ABC, 256), (0x167ABC, 262), (0x167ABC, 370),
    (0x167ABC, 384), (0x167ABC, 395), (0x167ABC, 403), (0x167ABC, 406),
    (0x18D944, 11), (0x18D944, 408), (0x18D944, 594), (0x18D944, 603),
    (0x18D944, 620), (0x18D944, 631), (0x18D944, 633),
])
def test_coherent_instruction_drift(moves, files, private, addr, index):
    """Changing the object and linked word together must still fail the Lean comparison."""
    text, symbols, _, image = private
    start = symbols[moves.LABELS[addr]]
    text[start + 4*index] ^= 1
    image.text[addr - image.base + 4*index] ^= 1
    with pytest.raises(ValueError, match="stale BundleCall"):
        moves.check(*files, moves.TARGET.read_text(), "\ndef commands : Records\n")


@pytest.mark.parametrize("mode", ["destination", "opcode", "addend", "callee", "missing", "raw"])
def test_caller_calls(moves, files, private, parsed, mode):
    text, _, calls, image = private
    src, dst = 0x16EB5C + 4*409, 0x167ABC + 4*409 - image.base
    obj, linked = files
    assert calls[src] == moves.LABELS[0x24FD4]
    if mode == "destination":
        image.text[dst] ^= 1
    elif mode == "opcode":
        image.text[dst+3] ^= 0x80
    elif mode == "addend":
        text[src] ^= 1
    elif mode == "callee":
        calls[src] = moves.LABELS[0x2504C]
    elif mode == "missing":
        del calls[src]
    else:
        pos = parsed[4][src][0]
        obj = bytearray(obj)
        obj[pos+4] ^= 1
    with pytest.raises(ValueError, match="cleanup|BundleCall"):
        moves.check(obj, linked, moves.TARGET.read_text(), "\ndef commands : Records\n")


@pytest.mark.parametrize("mode", ["duplicate", "unaligned", "overlap", "kind", "table"])
def test_relocations(moves, files, parsed, mode):
    obj = bytearray(files[0])
    pos, _ = parsed[4][0x16EB5C+4*409]
    if mode == "duplicate":
        obj[5733288:5733296] = obj[pos:pos+8]
    elif mode == "unaligned":
        obj[pos] ^= 1
    elif mode == "overlap":
        struct.pack_into("<II", obj, 5733288, 0x16EB5C+4*393, 0x0F000000)
    elif mode == "kind":
        obj[pos+7] ^= 1
    else:
        obj[164] ^= 1
    with pytest.raises(ValueError, match="caller"):
        moves.records(obj)


@pytest.mark.parametrize("mode", ["alias", "extent", "stub", "duplicate", "tag", "symbol", "layout", "visibility", "scope"])
def test_symbols(moves, files, parsed, mode):
    _, symbols, _, image, _, ids = parsed
    obj, linked = files
    live = replace(image, local=dict(image.local))
    index = 7309040+16*ids[moves.LABELS[0x167ABC]]
    if mode == "alias":
        live.local["other"] = 0x167ABC
    elif mode == "extent":
        live.local["other"] = 0x167AC0
    elif mode == "stub":
        linked = bytearray(linked)
        linked[8314312+4*((0x3BE380-3902940)//12)] ^= 1
    elif mode == "duplicate":
        obj = bytearray(obj)
        obj[7309040:7309044] = obj[index:index+4]
    elif mode == "tag":
        obj = bytearray(obj)
        obj[index+5] ^= 1
    elif mode in ("visibility", "scope"):
        linked = bytearray(linked)
        index = 7 if mode == "visibility" else 22666
        linked[7944632+16*index+(4 if mode == "visibility" else 7)] ^= 1
    elif mode == "symbol":
        linked = bytearray(linked)
        linked[linked.index(moves.LABELS[0x2504C].encode()+b"\0", 8329032)] ^= 1
    else:
        linked = bytearray(linked)
        linked[1408+8] ^= 1
    with pytest.raises(ValueError, match="caller"):
        moves.targets(obj, linked, symbols, live)


@pytest.mark.parametrize("marker", [
    "inductive Block where", "def target :", "def window :", "  | .axt246 => ⟨",
    "  | .effect392 => ⟨", "  | .axt394 => ⟨", "  | .effect618 => ⟨", "0x94000000",
])
def test_proof_capture(moves, files, private, marker):
    source = moves.TARGET.read_text()
    assert marker in source
    with pytest.raises(ValueError, match="stale BundleCall"):
        moves.check(*files, source.replace(marker, "", 1), "\ndef commands : Records\n")


@pytest.fixture(scope="module")
def retained(moves, files):
    obj, _ = files
    return list(moves.link.native.extract(obj)), list(moves.helpers.extract(obj))


@pytest.mark.parametrize("pos", [32+24, 32+32, 32+40, 32+48, 32+56, 32+60, 104+64,
                                 744+24, 976+24, 1288+24, 0x24FD4, 0x2504C])
def test_mapping(moves, files, monkeypatch, pos, retained, parsed):
    """Keep the old symbol reader fixed to isolate the physical file capture."""
    obj, linked = files
    original = parsed[3]
    monkeypatch.setattr(moves.link, "linked", lambda _: original)
    monkeypatch.setattr(moves.link, "render", lambda *_: moves.link.TARGET.read_text())
    primary, other = retained
    monkeypatch.setattr(moves.link.native, "extract", lambda _: primary)
    monkeypatch.setattr(moves.helpers, "extract", lambda _: other)
    load = moves.TARGET.with_name("FastpqBundleLoad.lean").read_text()
    changed = bytearray(linked)
    changed[pos] ^= 1
    with pytest.raises(ValueError, match="stale BundleLoad"):
        moves.check(obj, changed, moves.TARGET.read_text(), load)
