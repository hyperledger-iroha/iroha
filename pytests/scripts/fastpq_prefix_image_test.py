"""Conformance and mutation checks for the q77 prefix release.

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
def prefix():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_prefix_image")


@pytest.fixture(scope="module")
def paths():
    rlib, bundle = os.getenv("FASTPQ_TEST_RLIB"), os.getenv("FASTPQ_TEST_BUNDLE")
    if not rlib or not bundle:
        pytest.skip("set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE")
    return Path(rlib).resolve(), Path(bundle).resolve()


@pytest.fixture(scope="module")
def parsed(prefix, paths):
    obj = prefix.inner.native.object_bytes(paths[0])
    image = prefix.inner.link.linked(paths[1].read_bytes())
    return obj, prefix.inner.native.text_section(obj), image


@pytest.fixture
def mutable(prefix, parsed, monkeypatch):
    """Use private buffers for each case and leave the compiled files untouched."""
    obj, (code, names, relocs), image = parsed
    text, symbols, calls = bytearray(code), dict(names), dict(relocs)
    image = replace(image, text=bytearray(image.text), local=dict(image.local),
                    stubs=dict(image.stubs))
    monkeypatch.setattr(prefix.inner.native, "text_section", lambda _: (text, symbols, calls))
    monkeypatch.setattr(prefix.inner.link, "linked", lambda _: image)
    return obj, text, symbols, calls, image


def test_prefix_graph(prefix):
    source = prefix.TARGET.read_text(encoding="utf-8")
    region = source.split("def words : Nat → List Nat\n")[1].split("  | _ => []")[0]
    rows = re.findall(r"^  \| (0x[0-9a-f]+) => \[([^]]+)\]$", region, re.MULTILINE)
    assert len(rows) == len(prefix.BODIES) == 10
    edges = {}
    for (addr, raw), (_, base, count, _) in zip(rows, prefix.BODIES, strict=True):
        words = [int(v, 16) for v in raw.split(",")]
        assert int(addr, 16) == base and len(words) == count
        for i, w in enumerate(words):
            if w >> 26 == 37:
                displacement = w & 0x3FFFFFF
                if displacement >= 1 << 25:
                    displacement -= 1 << 26
                edges[base, i] = base + 4 * (i + displacement)
    assert sum(b[2] for b in prefix.BODIES) == 188
    assert len(edges) == 23
    assert edges[0x2184DC, 9] == 0x7A584
    assert edges[0x2184DC, 19] == 0x744E4
    assert edges[0x7A110, 2] == edges[0x7A124, 2] == 0x7A138
    assert edges[0x7A138, 2] == 0x76334
    assert edges[0x76334, 2] == 0x345F04
    assert edges[0x345F04, 2] == 0x3BCBB0
    assert edges[0x3678A4, 52] == 0x3BC58C
    assert set(prefix.STUBS) <= set(edges.values())


def test_cli(prefix, paths, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_prefix_image.py", "--check", *map(str, paths)])
    prefix.main()
    out = capsys.readouterr().out
    assert "188 instructions and 23 calls in 10 prefix release bodies" in out
    assert "6 imported stubs and 4 address pairs" in out


@pytest.mark.parametrize("mode", [
    "addend", "destination", "relocation", "unwind", "same_change", "page", "register",
    "unlinked", "duplicate_row", "missing_row",
])
def test_instruction_mutations(prefix, mutable, mode):
    obj, text, _, calls, image = mutable
    source = prefix.TARGET.read_text(encoding="utf-8")
    start, base, _, _ = prefix.BODIES[0]
    offset = base - image.base
    if mode == "addend":
        text[start + 4 * 9] ^= 1
    elif mode == "destination":
        image.text[offset + 4 * 9] ^= 1
    elif mode == "relocation":
        calls[start + 4 * 9] = calls[start + 4 * 19]
    elif mode == "unwind":
        del calls[start + 4 * 25]
    elif mode == "same_change":
        text[start] ^= 1
        image.text[offset] ^= 1
    elif mode == "page":
        text[prefix.PAGES[0][0] + 1] ^= 1  # Another ADRP encoding at the right site.
    elif mode == "register":
        image.text[0x3678A4 - image.base + 4 * 34] ^= 1
    elif mode == "unlinked":
        image.text[offset] ^= 1
    else:
        row = next(s for s in source.splitlines(keepends=True) if s.startswith("  | 0x7a138 =>"))
        source = source.replace(row, row * (2 if mode == "duplicate_row" else 0))
    with pytest.raises(ValueError, match="opcode|destination|unaccounted|address pair|PrefixRelease"):
        prefix.check(obj, None, source)


@pytest.mark.parametrize("mode", ["alias", "extent", "object", "renamed", "helper"])
def test_symbol_mutations(prefix, mutable, mode):
    obj, _, symbols, calls, image = mutable
    start, base, _, name = prefix.BODIES[0]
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
        original = prefix.PRECONDITIONS[0][2]
        calls[0x36E948 + 4 * 35] = original + "_other"
        image.local[original + "_other"] = image.local.pop(original)
    with pytest.raises(ValueError, match="prefix symbol|prefix extent"):
        prefix.check(obj, None, prefix.TARGET.read_text(encoding="utf-8"))


@pytest.mark.parametrize("addr", [0x3BBC50, 0x3BE32C, 0x3B9B50, 0x3BC58C, 0x3BBCB0, 0x3BCBB0])
def test_import_disambiguator(prefix, mutable, addr):
    obj, _, _, calls, image = mutable
    label = prefix.STUBS[addr]
    image.stubs[label + "_other"] = image.stubs.pop(label)
    for pc, target in calls.items():
        if target == label:
            calls[pc] = label + "_other"
    with pytest.raises(ValueError, match="wrong prefix stub"):
        prefix.check(obj, None, prefix.TARGET.read_text(encoding="utf-8"))


@pytest.mark.parametrize("mode", ["index", "kind", "missing", "extra", "label", "count"])
def test_page_relocations(prefix, parsed, mode):
    obj = bytearray(parsed[0])
    record = 5733288 + 8 * 9313
    assert struct.unpack_from("<II", obj, record) == (prefix.PAGES[0][0], 0x3D002B73)
    if mode == "index":
        obj[record + 4] ^= 1
    elif mode == "kind":
        obj[record + 7] ^= 1
    elif mode == "missing":
        struct.pack_into("<I", obj, record, 0)
    elif mode == "extra":
        struct.pack_into("<II", obj, 5733288, 0x21F57C, 0x3D002B73)
    elif mode == "label":
        obj[7309040 + 16 * 0x2B73] ^= 1
    else:
        obj[104 + 60] ^= 1
    with pytest.raises(ValueError, match="prefix"):
        prefix.page_words(obj)
