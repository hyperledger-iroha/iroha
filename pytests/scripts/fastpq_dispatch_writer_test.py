"""Check both memo publisher specializations and the FnMut closure dispatch."""

from dataclasses import replace
import importlib
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest


SUCCESS = ("Matched 28 writer windows, 576 arm64 words, 34 BR26 sites, "
           "10 page operands and 4 vtable pointers.")


@pytest.fixture(scope="module")
def writer():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_writer")


def test_retained(writer):
    proc = subprocess.run([sys.executable, "-B", writer.__file__, "--check"],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.strip() == SUCCESS
    for suffix in ("Force", "Take", "Vtable", "Call", "Try", "Start", "Write", "Init"):
        a, b = (writer.RETAINED[prefix + suffix] for prefix in ("computed", "prepared"))
        assert a.words == b.words and a.pc != b.pc
    assert writer.RETAINED["computedInit"].calls == ((5, "computedValue"),)
    assert writer.RETAINED["preparedInit"].calls == ((5, "preparedValue"),)
    assert writer.RETAINED["preparedValue"].calls == ((13, "memcpy"), (17, "memcpy"))


@pytest.mark.parametrize(("key", "index"), [
    ("computedCold", 2), ("computedBranch", 6), ("computedError", 3),
    ("computedErrorBack", 0), ("computedSubmit", 21), ("computedTry", 13),
    ("preparedTry", 9), ("computedTake", 17), ("preparedTake", 11),
    ("computedForce", 30), ("preparedForce", 34), ("computedCall", 8),
    ("preparedVtable", 4), ("computedValue", 2), ("computedInit", 5),
    ("computedWrite", 27), ("preparedWrite", 29), ("preparedValue", 8),
    ("install", 10), ("tryInsert", 11), ("setValue", 25),
])
def test_word_drift(writer, key, index):
    source = writer.LEAN.read_text(encoding="utf8")
    start, rest = source.split(f"def {key} : List Nat :=\n")
    words = list(writer.RETAINED[key].words)
    words[index] ^= 1
    changed = "[" + ",".join(map(hex, words)) + "]"
    bad = start + f"def {key} : List Nat :=\n" + changed + rest[rest.index("]")+1:]
    with pytest.raises(ValueError, match=f"Lean {key} words differ"):
        writer.check(bad, writer.RETAINED)


@pytest.mark.parametrize("old", ["0xa01260", "0xa01288", "0x00000008"])
def test_table_drift(writer, old):
    source = writer.LEAN.read_text(encoding="utf8")
    with pytest.raises(ValueError, match="Table"):
        writer.check(source.replace(old, "0x00000010", 1), writer.RETAINED)


def test_closures_are_distinct(writer):
    records = dict(writer.RETAINED)
    records["computedInit"] = replace(records["computedInit"], calls=((5, "preparedValue"),))
    with pytest.raises(ValueError, match="records differ"):
        writer.check(writer.LEAN.read_text(encoding="utf8"), records)


def test_vtable_and_page_relocations(writer, monkeypatch):
    """Exercise the nlist checks independently of the whole-library digest."""
    strings = bytearray()
    symbols = bytearray()
    indices = {}
    rel = bytearray()
    code = bytearray(0x130000)
    owners = ("computedForce", "computedTake")

    def symbol(key, name, ty, sec, addr):
        indices[key] = len(symbols)//16
        symbols.extend(struct.pack("<IBBHQ", len(strings), ty, sec, 0, addr))
        strings.extend(name.encode() + b"\0")

    def relocation(pc, kind, key):
        return struct.pack("<II", pc, kind << 24 | indices[key])

    for owner in owners:
        pc, size, name = writer.SYMBOLS[owner]
        symbol(owner, name, 15, 1, pc)
        symbol(owner+"End", "end", 31, 1, pc+size)
        r = writer.RETAINED[owner]
        struct.pack_into(f"<{len(r.words)}I", code, pc, *r.words)
        for i, target in r.calls:
            name = writer.IMPORTS[target] if target in writer.IMPORTS else writer.SYMBOLS[target][2]
            symbol(target, name, 1, 0, 0)
            rel.extend(relocation(pc+i*4, writer.BR26, target))
    for key in ("computedVtable", "preparedVtable", "preparedWrite"):
        symbol(key, writer.SYMBOLS[key][2], 1, 0, 0)
    base = writer.PAGES["location"][0]
    at = writer.PAGES["computedTable"][0]-base
    body = bytearray(at+40)
    struct.pack_into("<5Q", body, at, *writer.VTABLE)
    pointers = (relocation(at+24, writer.POINTER, "computedVtable") +
                relocation(at+32, writer.POINTER, "computedTake"))
    for idx, target in writer.PAGE_SITES["computedForce"]:
        pc = writer.SYMBOLS["computedForce"][0] + 4*idx
        ptr, name = writer.PAGES[target]
        symbol(target, name, 14, 5, ptr)
        rel.extend(relocation(pc, writer.PAGE21, target))
        rel.extend(relocation(pc+4, writer.PAGEOFF12, target))

    def run(data=body, text_reloc=rel, table_reloc=pointers):
        monkeypatch.setattr(writer, "tables", lambda raw: (code, text_reloc, symbols, 0, len(raw)))
        monkeypatch.setattr(writer, "const_section", lambda raw: (base, data, table_reloc))
        writer.check_member(bytes(strings), owners)

    run()
    for wrong in (pointers[8:], pointers+pointers, pointers[:8]+relocation(at+32, 14, "computedVtable"),
                  relocation(at+24, 14, "preparedVtable")+pointers[8:],
                  relocation(at+24, 12, "computedVtable")+pointers[8:]):
        with pytest.raises(ValueError):
            run(table_reloc=wrong)
    for wrong in (rel[:8]+rel, rel[:-8],
                  rel[:16]+relocation(writer.SYMBOLS["computedTake"][0]+100, writer.BR26,
                                      "preparedWrite")+rel[24:],
                  rel[:24]+relocation(pc-8, writer.PAGE21, "location")+rel[32:]):
        with pytest.raises(ValueError):
            run(text_reloc=wrong)
    body[-1] = 1
    with pytest.raises(ValueError, match="wrong closure vtable"):
        run()


def test_const_section_bounds(writer):
    data = bytearray(32+72+5*80+40)
    struct.pack_into("<I", data, 16, 1)
    struct.pack_into("<II", data, 32, 0x19, 72+5*80)
    offset = 32+72+4*80
    struct.pack_into("<16s16sQQ4I", data, offset, b"__const", b"__DATA", 8, 40, len(data)-40, 3, 0, 0)
    base, section, relocs = writer.const_section(data)
    assert base == 8 and len(section) == 40 and not relocs
    with pytest.raises(ValueError, match="out of range"):
        writer.const_section(data[:-1])
    data[offset] = 0
    with pytest.raises(ValueError, match="wrong writer data"):
        writer.const_section(data)


def test_wrong_archive(writer, tmp_path):
    (tmp_path / writer.digest.MODEL).write_bytes(b"wrong archive")
    with pytest.raises(ValueError, match="SHA-256 differs"):
        writer.archive(tmp_path)


def test_original_archive(writer):
    deps = os.environ.get("FASTPQ_DISPATCH_PROVIDER_DEPS")
    if not deps:
        pytest.skip("set FASTPQ_DISPATCH_PROVIDER_DEPS for the original archive")
    proc = subprocess.run([sys.executable, "-B", writer.__file__, "--check", "--deps", deps],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.splitlines()[-1] == SUCCESS
    for member, (sha, _) in writer.MEMBERS.items():
        assert f"{member} member SHA-256 {sha}" in proc.stdout
