"""Check the q77 DecodedProof drop capture and mutations of its input records.

Set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE for the binary comparisons.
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
def decoded():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_decoded_image")


@pytest.fixture(scope="module")
def paths():
    rlib, bundle = os.getenv("FASTPQ_TEST_RLIB"), os.getenv("FASTPQ_TEST_BUNDLE")
    if not rlib or not bundle:
        pytest.skip("set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE")
    return Path(rlib).resolve(), Path(bundle).resolve()


@pytest.fixture(scope="module")
def files(decoded, paths):
    return decoded.inner.native.object_bytes(paths[0]), paths[1].read_bytes()


@pytest.fixture(scope="module")
def parsed(decoded, files):
    obj, linked = files
    return (decoded.inner.native.text_section(obj), decoded.inner.link.linked(linked),
            decoded.selected_records(obj), decoded.symbol_pairs(obj, linked))


@pytest.fixture
def mutable(decoded, parsed, monkeypatch):
    """Private buffers let each test mutate exactly one parsed field."""
    (code, symbols, calls), image, records, pairs = parsed
    code, symbols, calls = bytearray(code), dict(symbols), dict(calls)
    image = replace(image, text=bytearray(image.text), local=dict(image.local),
                    stubs=dict(image.stubs))
    monkeypatch.setattr(decoded.inner.native, "text_section", lambda _: (code, symbols, calls))
    monkeypatch.setattr(decoded.inner.link, "linked", lambda _: image)
    monkeypatch.setattr(decoded, "selected_records", lambda _: records)
    monkeypatch.setattr(decoded, "symbol_pairs", lambda *_: pairs)
    return code, symbols, calls, image


def test_graph(decoded):
    source = decoded.TARGET.read_text(encoding="utf-8")
    rows = re.findall(r"^  \| (0x[0-9a-f]+) => \[([^]]+)\]$", source, re.MULTILINE)
    assert len(rows) == len(decoded.BODIES) == 34
    edges = {}
    for (addr, raw), (_, base, count, _) in zip(rows, decoded.BODIES, strict=True):
        words = [int(w, 16) for w in raw.split(",")]
        assert int(addr, 16) == base and len(words) == count
        for i, word in enumerate(words):
            if word >> 26 == 37:
                displacement = word & 0x3FFFFFF
                if displacement >= 1 << 25:
                    displacement -= 1 << 26
                edges[base, i] = base + 4*(i + displacement)
    assert sum(b[2] for b in decoded.BODIES) == 577
    assert len(edges) == 101
    assert edges[0x7A1D8, 4] == 0x7A34C
    assert edges[0x7A1D8, 8] == edges[0x7A1D8, 16] == 0x7A234
    assert edges[0x7A234, 20] == 0x71040
    assert edges[0x71040, 4] == 0x7D2E0
    assert edges[0x3205C8, 6] == 0x3BB1F4
    assert set(edges.values()) == ({int(k, 16) for k, _ in rows} - {decoded.ROOT}) | decoded.STUBS.keys()


def test_cli(decoded, paths, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_decoded_image.py", "--check", *map(str, paths)])
    decoded.main()
    out = capsys.readouterr().out
    assert "577 instructions and 101 calls in 34 cleanup routines" in out
    assert "6 imported stubs and lazy bindings" in out
    assert "four calls from two verifier closures" in out


@pytest.mark.parametrize("mode", [
    "addend", "target", "relocation", "unwind", "deep", "same_change", "array",
    "alias", "interior", "stub", "object", "caller", "closure", "return",
])
def test_mutations(decoded, files, mutable, mode):
    code, symbols, calls, image = mutable
    start, base, _, name = decoded.BODIES[0]
    if mode == "addend":
        code[start + 4*4] ^= 1
    elif mode == "target":
        image.text[base - image.base + 4*4] ^= 1
    elif mode == "relocation":
        calls[start + 4*4] = calls[start + 4*8]
    elif mode == "unwind":
        del calls[start + 4*22]
    elif mode == "deep":
        image.text[0x7A34C - image.base + 4*32] ^= 1
    elif mode == "same_change":
        code[start] ^= 1
        image.text[base - image.base] ^= 1
    elif mode == "array":
        image.text[0x7D2E0 - image.base] ^= 1
    elif mode == "alias":
        image.local["alias"] = base
    elif mode == "interior":
        image.local["internal"] = base+4
    elif mode == "stub":
        label = decoded.STUBS[0x3BB1F4]
        image.stubs[label + "_other"] = image.stubs.pop(label)
    elif mode == "object":
        symbols[name + "_other"] = symbols.pop(name)
    elif mode == "caller":
        del calls[decoded.CALLERS[0][0] + 4*111]
    elif mode == "closure":
        symbol = decoded.CALLERS[1][3]
        image.local[symbol] += 4
    else:
        image.text[decoded.CALLERS[1][1] - image.base + 4*118] ^= 1
    with pytest.raises(ValueError, match="cleanup|stale Lean"):
        decoded.check(*files, decoded.TARGET.read_text(), decoded.LINK.read_text())


@pytest.mark.parametrize("mode", ["count", "duplicate", "kind", "alignment", "overlap"])
def test_relocation_records(decoded, files, parsed, mode):
    obj = bytearray(files[0])
    start = decoded.BODIES[0][0]
    pos, _ = parsed[2][start+4*4]
    if mode == "count":
        obj[104+60] ^= 1
    elif mode == "duplicate":
        obj[5733288:5733296] = obj[pos:pos+8]
    elif mode == "kind":
        obj[pos+7] ^= 1
    elif mode == "alignment":
        obj[pos] ^= 1
    else:
        struct.pack_into("<II", obj, 5733288, decoded.WINDOWS[-1][0]-4, 0x0F000000)
    with pytest.raises(ValueError, match="cleanup"):
        decoded.selected_records(obj)


@pytest.mark.parametrize("mode", ["object", "linked", "indirect", "duplicate", "nlist"])
def test_symbols(decoded, files, parsed, mode):
    obj, linked = map(bytearray, files)
    label = decoded.BODIES[0][3]
    idx = parsed[3][0][label]
    if mode == "indirect":
        linked[8314312+4*272] ^= 1
    elif mode == "linked":
        linked[linked.index(label.encode() + b"\0", 8329032)] ^= 1
    elif mode == "object":
        obj[obj.index(label.encode() + b"\0", 7791040) + len(label)] ^= 1
    elif mode == "duplicate":
        obj[7309040:7309044] = obj[7309040+16*idx:7309044+16*idx]
    else:
        linked[1408+8] ^= 1
    with pytest.raises(ValueError, match="cleanup"):
        decoded.symbol_pairs(obj, linked)


@pytest.mark.parametrize("offset", [
    976+24, 264+32, 1048+68, 1360+32, 1512, 1584+24, 8314312+4*1830, 8329032+4717435,
    8314312+4*(1849+272), 0x514880,
    0x3B9A9C, 0x3BF07C, 0x3BF07C+4, 0x3BF07C+8, 5406952+0x7EC8+5, 0x3BE3B0,
])
def test_import_mutations(decoded, files, mutable, offset):
    obj, linked = files
    changed = bytearray(linked)
    changed[offset] ^= 1
    with pytest.raises(ValueError, match="lazy|stale Lean"):
        decoded.check(obj, changed, decoded.TARGET.read_text(), decoded.LINK.read_text())


@pytest.mark.parametrize("marker", [
    "def root", "def bodies", "  | 0x7a1d8 =>", "  | .at167870 =>", "  | .at7a1d8 =>",
    "def pair", "=> some ⟨[", "0x5f5f", "def binder", "def lazyData", "  | .dropIndices => ⟨",
])
def test_stale_data(decoded, files, mutable, marker):
    source, proof = decoded.TARGET.read_text(), decoded.LINK.read_text()
    assert marker in source or marker in proof
    with pytest.raises(ValueError, match="stale Lean"):
        decoded.check(*files, source.replace(marker, "", 1), proof.replace(marker, "", 1))
