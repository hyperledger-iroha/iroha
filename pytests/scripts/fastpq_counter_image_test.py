"""Conformance and negative tests for the q77 counter and report cleanup captures.

Set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE to include the binary comparisons.
"""

from dataclasses import replace
import importlib
import os
from pathlib import Path
import re
import struct
import sys

import pytest


@pytest.fixture(scope="module")
def counter():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_counter_image")


@pytest.fixture(scope="module")
def source(counter):
    return counter.DROP_TARGET.read_text(encoding="utf-8")


@pytest.fixture(scope="module")
def paths():
    rlib, bundle = os.getenv("FASTPQ_TEST_RLIB"), os.getenv("FASTPQ_TEST_BUNDLE")
    if not rlib or not bundle:
        pytest.skip("set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE")
    return Path(rlib).resolve(), Path(bundle).resolve()


@pytest.fixture(scope="module")
def parsed(counter, paths):
    obj = counter.inner.native.object_bytes(paths[0])
    return counter.inner.native.text_section(obj), counter.inner.link.linked(paths[1].read_bytes())


@pytest.fixture
def mutable(counter, parsed, monkeypatch):
    """Keep the two captures on disk immutable, including in the failure cases."""
    (code, syms, relocs), image = parsed
    text, symbols, calls = bytearray(code), dict(syms), dict(relocs)
    image = replace(image, text=bytearray(image.text), local=dict(image.local),
                    stubs=dict(image.stubs))
    monkeypatch.setattr(counter.inner.native, "text_section", lambda _: (text, symbols, calls))
    monkeypatch.setattr(counter.inner.link, "linked", lambda _: image)
    return text, symbols, calls, image


def test_counter_layout(counter):
    source = counter.TARGET.read_text(encoding="utf-8")
    windows = [(name, base, lo, hi - lo) for _, _, base, _, regions in counter.OWNERS
               for name, lo, hi in regions]
    assert len(windows) == 12 and sum(n for _, _, _, n in windows) == 202
    assert (source.count(".same "), source.count(".page "), source.count(".call ")) == (171, 16, 15)
    for name, base, lo, count in windows:
        block = source.split(f"def {name} : Slice := ⟨{base},{lo},", 1)[1].split("]⟩", 1)[0]
        assert len(re.findall(r"\.(?:same|page|call) ", block)) == count


def test_drop_graph(counter, source):
    """Independently decode the linked BL targets, including cleanup after RET."""
    records = re.findall(r"^  \| (0x[0-9a-f]+) => \[([^]]+)\]$", source, re.MULTILINE)
    rows = {int(k, 16): [int(w, 16) for w in words.split(",")] for k, words in records}
    assert len(records) == len(rows) == 19
    assert sum(map(len, rows.values())) == 185
    assert {b: len(ws) for b, ws in rows.items()} == {b: n for _, b, n in counter.DROP_BODIES}
    assert set(counter.DROP_STUBS) == {0x3B9AF0, 0x3B9B5C, 0x3BC22C, 0x3BB1F4}
    assert rows.keys().isdisjoint(counter.DROP_STUBS)
    edges = {}
    for base, words in rows.items():
        for i, word in enumerate(words):
            if word >> 26 == 37:
                delta = word & 0x3FFFFFF
                if delta >= 1 << 25:
                    delta -= 1 << 26
                edges[base, i] = base + 4 * (i + delta)
    assert len(edges) == 32
    assert sum(i > rows[b].index(0xD65F03C0) for b, i in edges) == 6
    assert edges[0x7A9D0, 2] == 0x3B9B5C
    assert edges[0x320B8C, 3] == 0x3BC22C
    assert edges[0x320464, 6] == edges[0x3201B8, 6] == 0x3BB1F4
    assert counter.DROP_SITES == {
        1106: 0x7AC6C, 1110: 0x7A8C0, 1114: 0x3B9AF0, 1117: 0x73408, 1120: 0x7A67C,
    }
    reached = set(counter.DROP_SITES.values())
    while new := {v for (b, _), v in edges.items() if b in reached} - reached:
        reached.update(new)
    assert rows.keys() <= reached


def test_check_both_captures(counter, paths, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_counter_image.py", "--check", *map(str, paths)])
    counter.main()
    output = capsys.readouterr().out
    assert "202 counter instructions and 15 call sites in 5 functions" in output
    assert "185 instructions and 32 calls in 19 complete drop bodies" in output
    assert "4 imported stubs and 10 caller sites" in output


@pytest.mark.parametrize("mode", ["data", "call", "page", "extent"])
def test_counter_mutations(counter, mutable, mode):
    text, syms, calls, image = mutable
    _, start, base, _, windows = counter.OWNERS[1]
    _, lo, hi = next(region for region in windows if region[0] == "quotient")
    if mode == "data":
        image.text[base - image.base + 4 * 5] ^= 1
    elif mode == "call":
        i = next(i for i in range(lo, hi) if start + i * 4 in calls)
        del calls[start + 4 * i]
    elif mode == "page":
        i = next(i for i in range(lo, hi) if start + 4*i not in calls and
                 text[start + 4*i:start + 4*i + 4] !=
                 image.text[base - image.base + 4*i:base - image.base + 4*i + 4])
        struct.pack_into("<I", image.text, base - image.base + 4*i, 0x14000001)
    else:
        syms["interior"] = start + 4
    with pytest.raises(ValueError, match="counter"):
        counter.render(None, None)


@pytest.mark.parametrize("mode", ["object", "linked", "relocation", "unwind", "both"])
def test_drop_mutations(counter, mutable, source, mode):
    text, _, calls, image = mutable
    start, base = 0x7A4A8, 0x73408 - image.base
    if mode == "object":
        text[start + 4 * 4] ^= 1  # BL now has a nonzero addend.
    elif mode == "linked":
        image.text[base + 4 * 14] ^= 1
    elif mode == "relocation":
        calls[start + 4 * 4] = calls[start + 4 * 7]
    elif mode == "unwind":
        del calls[start + 4 * 20]  # The last BL occurs after RET.
    else:
        # Even if the object and image agree, they must match the Lean table.
        text[start] ^= 1
        image.text[base] ^= 1
    with pytest.raises(ValueError, match="BL opcode|branch destination|unaccounted|ReportDrop.words"):
        counter.check_drops(None, None, source)


@pytest.mark.parametrize("mode", ["alias", "object", "linked"])
def test_drop_extent_and_identity(counter, mutable, source, mode):
    _, syms, _, image = mutable
    if mode == "alias":
        image.local["alias"] = 0x7AC6C
    elif mode == "object":
        syms["interior"] = 0x81D10
    else:
        image.local["interior"] = 0x7AC70
    with pytest.raises(ValueError, match="wrong drop (symbol|extent)"):
        counter.check_drops(None, None, source)


@pytest.mark.parametrize("address", [0x3B9AF0, 0x3B9B5C, 0x3BC22C, 0x3BB1F4])
def test_import_disambiguator(counter, mutable, source, address):
    _, _, calls, image = mutable
    symbol = counter.DROP_STUBS[address]
    # Preserve the slot and method name, changing both symbol tables together.
    image.stubs[symbol + "_other"] = image.stubs.pop(symbol)
    for pc, name in calls.items():
        if name == symbol:
            calls[pc] = symbol + "_other"
    with pytest.raises(ValueError, match="wrong drop stub"):
        counter.check_drops(None, None, source)


@pytest.mark.parametrize("kind", ["21AxtTransferSegmentAir", "25ExecutionEffectSegmentAir"])
def test_each_caller_is_checked(counter, mutable, source, kind):
    _, syms, _, image = mutable
    label = counter.inner.body(syms, "bound", kind)
    image.text[image.local[label] - image.base + 4 * 1114] ^= 1
    with pytest.raises(ValueError, match="wrong drop call"):
        counter.check_drops(None, None, source)


@pytest.mark.parametrize("copies", [0, 2])
def test_entire_lean_table_is_checked(counter, mutable, source, copies):
    row = "  | 0x39a21c => [0xd65f03c0]\n"
    assert source.count(row) == 1
    with pytest.raises(ValueError, match="ReportDrop.words"):
        counter.check_drops(None, None, source.replace(row, row * copies))


def test_drop_object_capture(counter, paths):
    obj = counter.inner.native.object_bytes(paths[0])
    linked = paths[1].read_bytes()
    capture = counter.drop_capture(obj, linked)
    assert capture in counter.DROP_LINK.read_text(encoding="utf-8")
    assert capture.count(" => ⟨") == 19
    assert capture.count("0x94000000") == 32


def test_drop_record_disagreement(counter, paths):
    obj = counter.inner.native.object_bytes(paths[0])
    linked = bytearray(paths[1].read_bytes())
    struct.pack_into("<I", linked, 184 + 72, 16)
    with pytest.raises(ValueError, match="drop stub layout"):
        counter.drop_capture(obj, bytes(linked))
