"""Conformance and mutation checks for the q77 observer.

Set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE for the object and linked comparisons.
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
def observer():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_observer_image")


@pytest.fixture(scope="module")
def paths():
    rlib, bundle = os.getenv("FASTPQ_TEST_RLIB"), os.getenv("FASTPQ_TEST_BUNDLE")
    if not rlib or not bundle:
        pytest.skip("set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE")
    return Path(rlib).resolve(), Path(bundle).resolve()


@pytest.fixture(scope="module")
def parsed(observer, paths):
    obj = observer.inner.native.object_bytes(paths[0])
    image = observer.inner.link.linked(paths[1].read_bytes())
    return obj, observer.inner.native.text_section(obj), image


@pytest.fixture
def mutable(observer, parsed, monkeypatch):
    """Use private buffers for each case and leave the compiled files untouched."""
    obj, (code, names, relocs), image = parsed
    text, symbols, calls = bytearray(code), dict(names), dict(relocs)
    image = replace(image, text=bytearray(image.text), local=dict(image.local),
                    stubs=dict(image.stubs))
    monkeypatch.setattr(observer.inner.native, "text_section", lambda _: (text, symbols, calls))
    monkeypatch.setattr(observer.inner.link, "linked", lambda _: image)
    return obj, text, symbols, calls, image


def test_observer_graph(observer):
    source = observer.TARGET.read_text(encoding="utf-8")
    region = source.split("def words : Nat → List Nat\n")[1].split("  | _ => []")[0]
    rows = re.findall(r"^  \| (0x[0-9a-f]+) => \[([^]]+)\]$", region, re.MULTILINE)
    assert len(rows) == len(observer.BODIES) == 8
    edges = {}
    for (addr, raw), (_, base, count, _) in zip(rows, observer.BODIES, strict=True):
        words = [int(v, 16) for v in raw.split(",")]
        assert int(addr, 16) == base and len(words) == count
        for i, w in enumerate(words):
            if w >> 26 == 37:
                displacement = w & 0x3FFFFFF
                if displacement >= 1 << 25:
                    displacement -= 1 << 26
                edges[base, i] = base + 4 * (i + displacement)
    assert sum(b[2] for b in observer.BODIES) == 272
    assert len(edges) == 29
    for base, schema in [(0xFB2E8, 0x321044), (0xFB3DC, 0x34E0DC)]:
        assert edges[base, 6] == schema
        assert edges[base, 24] == edges[base, 55] == 0x2F2998
        assert edges[base, 33] == edges[base, 39] == edges[base, 53] == 0x3BE380
    assert edges[0x321044, 9] == edges[0x34E0DC, 5] == 0x369328
    assert edges[0x2F2998, 4] == 0x2F2A54
    assert edges[0x2F2998, 17] == 0x328424
    assert edges[0x2F2998, 34] == 0x25A624
    assert edges[0x2F2998, 37] == 0x74458
    assert [edges[0x2F2A54, i] for i in (7, 11, 16, 27, 32)] == [
        0x1FCB90, 0x160C8, 0x3863C4, 0x34C1FC, 0x78068]
    assert set(observer.STUBS) <= set(edges.values())


def test_cli(observer, paths, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_observer_image.py", "--check", *map(str, paths)])
    observer.main()
    out = capsys.readouterr().out
    assert "272 instructions and 29 calls in 8 observer bodies" in out
    assert "3 imported stubs and 4 address pairs" in out


@pytest.mark.parametrize("mode", [
    "addend", "destination", "relocation", "unwind", "same_change", "page", "register",
    "unlinked", "duplicate_row", "missing_row",
])
def test_instruction_mutations(observer, mutable, mode):
    obj, text, _, calls, image = mutable
    source = observer.TARGET.read_text(encoding="utf-8")
    start, base, _, _ = observer.BODIES[0]
    offset = base - image.base
    if mode == "addend":
        text[start + 4 * 6] ^= 1
    elif mode == "destination":
        image.text[offset + 4 * 6] ^= 1
    elif mode == "relocation":
        calls[start + 4 * 6] = calls[start + 4 * 24]
    elif mode == "unwind":
        del calls[0x2F9A3C + 4 * 41]
    elif mode == "same_change":
        text[start] ^= 1
        image.text[offset] ^= 1
    elif mode == "page":
        text[observer.PAGES[0][0] + 1] ^= 1  # Another ADRP encoding at the right site.
    elif mode == "register":
        image.text[0x34E0DC - image.base + 4 * 14] ^= 1
    elif mode == "unlinked":
        image.text[offset] ^= 1
    else:
        row = next(s for s in source.splitlines(keepends=True) if s.startswith("  | 0x2f2998 =>"))
        source = source.replace(row, row * (2 if mode == "duplicate_row" else 0))
    with pytest.raises(ValueError, match="opcode|destination|unaccounted|address pair|ReportObserver"):
        observer.check(obj, None, source)


@pytest.mark.parametrize("mode", ["alias", "extent", "object", "renamed", "helper"])
def test_symbol_mutations(observer, mutable, mode):
    obj, _, symbols, calls, image = mutable
    start, base, _, name = observer.BODIES[0]
    if mode == "alias":
        image.local["alias"] = base
    elif mode == "extent":
        image.local["interior"] = base + 4
    elif mode == "object":
        symbols["interior"] = start + 4
    elif mode == "renamed":
        symbols[name + "_other"] = symbols.pop(name)
        image.local[name + "_other"] = image.local.pop(name)
    else:
        original = observer.EXTERNAL[0][2]
        calls[0x2F9A3C + 4 * 37] = original + "_other"
        image.local[original + "_other"] = image.local.pop(original)
    with pytest.raises(ValueError, match="observer symbol|observer extent"):
        observer.check(obj, None, observer.TARGET.read_text(encoding="utf-8"))


@pytest.mark.parametrize("addr", [0x3BBC50, 0x3BE32C, 0x3BE380])
def test_import_disambiguator(observer, mutable, addr):
    obj, _, _, calls, image = mutable
    label = observer.STUBS[addr]
    image.stubs[label + "_other"] = image.stubs.pop(label)
    for pc, target in calls.items():
        if target == label:
            calls[pc] = label + "_other"
    with pytest.raises(ValueError, match="wrong observer stub"):
        observer.check(obj, None, observer.TARGET.read_text(encoding="utf-8"))


@pytest.mark.parametrize("mode", ["index", "kind", "missing", "extra", "label", "count"])
def test_page_relocations(observer, parsed, mode):
    obj = bytearray(parsed[0])
    record = 5733288 + 8 * 12983
    assert struct.unpack_from("<II", obj, record) == (observer.PAGES[0][0], 0x3D001853)
    if mode == "index":
        obj[record + 4] ^= 1
    elif mode == "kind":
        obj[record + 7] ^= 1
    elif mode == "missing":
        struct.pack_into("<I", obj, record, 0)
    elif mode == "extra":
        struct.pack_into("<II", obj, 5733288, 0x102388, 0x3D001853)
    elif mode == "label":
        obj[7309040 + 16 * 0x1853] ^= 1
    else:
        obj[104 + 60] ^= 1
    with pytest.raises(ValueError, match="observer"):
        observer.page_words(obj)


@pytest.mark.parametrize("index", [0, 1])
@pytest.mark.parametrize("mode", ["object", "symbol", "bundle", "section"])
def test_identities(observer, paths, parsed, index, mode):
    obj, linked = bytearray(parsed[0]), bytearray(paths[1].read_bytes())
    symbol, value, addr, label = observer.IDENTITIES[index]
    if mode == "object":
        obj[value + 1192] ^= 1
    elif mode == "symbol":
        obj[7309040 + 16 * symbol + 8] ^= 1
    elif mode == "bundle":
        linked[addr + len(label) - 1] ^= 1
    else:
        linked[424 + 32] ^= 1
    with pytest.raises(ValueError, match="observer"):
        observer.check_identities(obj, linked)
