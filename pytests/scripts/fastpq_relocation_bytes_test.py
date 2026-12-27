"""Replay raw Mach-O records without using the production capture parsers.

Set FASTPQ_TEST_RLIB to the single-unit .rlib or extracted object and
FASTPQ_TEST_BUNDLE to the Darwin arm64 bundle linked from that object.
"""

import ast
from bisect import bisect_right
from dataclasses import dataclass
import os
from pathlib import Path
import re
import struct
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2] / "formal/lean/Fastpq/Security"
LEAN = (ROOT / "RelocationBytes.lean").read_text(encoding="utf-8")
LINKED = (ROOT / "LinkImage.lean").read_text(encoding="utf-8")
WINDOWS = {
    key: ast.literal_eval(value)
    for key, value in re.findall(r"\| \.(\w+) => (\(\d+,\d+,\d+\))", LEAN)
}


def rows(table):
    body = LEAN.split(f"def {table} :", 1)[1].split(":=", 1)[1].split("\n\n", 1)[0]
    return ast.literal_eval(body.strip())


def original():
    pattern = r"-- (__R\S+)\n((?:-- \+\d+ \S+\n)*)def (\w+) : Image := ⟨(\[[^\]]+\])"
    for module in ("NativeImage", "CodegenImage"):
        source = (ROOT / f"{module}.lean").read_text(encoding="utf-8")
        for name, labels, owner, code in re.findall(pattern, source):
            calls = {int(k): v for k, v in re.findall(r"-- \+(\d+) (\S+)", labels)}
            yield owner, name, ast.literal_eval(code), calls


def regions(kind):
    tables = [kind + "Headers", kind + "Symbols"]
    if kind == "object":
        tables.extend(["relocations", "placeholders"])
    for key in tables:
        for offset, raw in rows(key):
            yield offset, bytes(raw)
    for old, _, new, name in rows("names"):
        yield old if kind == "object" else new, name.encode("ascii") + b"\0"


def compare(data, capture):
    for start, raw in capture:
        if data[start:start + len(raw)] != raw:
            raise ValueError(f"sparse capture differs at {start:#x}")


def test_capture_inventory():
    owners = list(original())
    assert len(WINDOWS) == len(owners) == 16
    assert sum(len(code) for _, _, code, _ in owners) == 460
    assert sum(len(calls) for *_, calls in owners) == 37
    assert len(rows("relocations")) == len(rows("placeholders")) == 37
    assert len(rows("objectSymbols")) == len(rows("bundleSymbols")) == 24
    labels = {name for _, name, _, _ in owners}
    labels.update(target for *_, calls in owners for target in calls.values())
    assert len(labels) == len(rows("names")) == 24
    assert labels == {name for *_, name in rows("names")}


@dataclass
class Image:
    text: int
    text_size: int
    file: int
    rel: int
    count: int
    symbols: dict
    stubs: dict


def image(data, kind):
    """Walk all load commands. Require unique selected symbols and stub indices."""
    magic, cpu, _, file_type, ncmd, size = struct.unpack_from("<6I", data)
    assert (magic, cpu, file_type) == (0xFEEDFACF, 0x100000C, kind)
    pos, sections, tables = 32, {}, {}
    for _ in range(ncmd):
        cmd, n = struct.unpack_from("<II", data, pos)
        assert 8 <= n <= 32 + size - pos
        if cmd == 25:
            count = struct.unpack_from("<I", data, pos + 64)[0]
            assert n == 72 + 80 * count
            for j in range(count):
                off = pos + 72 + 80 * j
                name, segment = struct.unpack_from("<16s16s", data, off)
                if segment.rstrip(b"\0") == b"__TEXT":
                    name = name.rstrip(b"\0")
                    assert name not in sections
                    sections[name] = struct.unpack_from("<QQ8I", data, off + 32)
        elif cmd in (2, 11, 29):
            assert cmd not in tables
            tables[cmd] = pos
        pos += n
    assert pos == 32 + size
    text, length, raw, _, reloc, count, *_ = sections[b"__text"]
    assert raw + length <= len(data) and reloc + 8 * count <= len(data)
    base, num, strings, size = struct.unpack_from("<4I", data, tables[2] + 8)
    assert base + 16 * num <= len(data) and strings + size <= len(data)
    wanted = {name.encode("ascii") for *_, name in rows("names")}
    symbols, stubs = {}, {}
    for i in range(num):
        ptr, ty, section, _, addr = struct.unpack_from("<IBBHQ", data, base + 16 * i)
        off = strings + ptr
        label = data[off:data.index(b"\0", off, strings + size)]
        if label in wanted:
            label = label.decode("ascii")
            assert label not in symbols
            assert (ty, section) in ((14, 1), (15, 1), (1, 0))
            symbols[label] = (i, base + 16 * i, off, addr)
    assert len(symbols) == len(wanted)
    if kind == 8:
        # LC_CODE_SIGNATURE covers a variable-size trailer. Its extent is
        # checked independently of the table bounds used in the proof.
        sig, sig_length = struct.unpack_from("<II", data, tables[29] + 8)
        assert strings + size == 13418248
        assert sig == ((strings + size + 15) & ~15)
        assert sig_length > 0 and sig + sig_length == len(data)
        addr, total, _, _, _, _, flags, first, width, _ = sections[b"__stubs"]
        assert width == 12 and total % width == 0 and flags & 255 == 8
        start, entries = struct.unpack_from("<II", data, tables[11] + 56)
        assert first + total // width <= entries
        for i in range(total // width):
            idx = struct.unpack_from("<I", data, start + (first + i) * 4)[0]
            assert idx < num and idx not in stubs
            stubs[idx] = addr + width * i
    return Image(text, length, raw, reloc, count, symbols, stubs)


def check_relocations(data, obj, linked, exe):
    """Visit the entire __text relocation table, including unselected records."""
    words = {
        k: ast.literal_eval(v) for k, v in re.findall(
            r"\| \.(\w+) => (\[[^\]]+\])", LINKED.split("def words :", 1)[1]
        )
    }
    starts, ends, expected = [], [], {}
    selected, sites = set(), set()
    for owner, label, before, calls in sorted(original(), key=lambda r: obj.symbols[r[1]][3]):
        index, _, _, base = obj.symbols[label]
        dest = exe.symbols[label][3]
        idx, first, count = WINDOWS[owner]
        assert (idx, count) == (index, len(calls))
        assert not ends or ends[-1] <= base
        starts.append(base)
        ends.append(base + 4 * len(before))
        assert ends[-1] <= obj.text + obj.text_size
        assert dest + 4 * len(before) <= exe.text + exe.text_size
        assert before[-1] == 0xD65F03C0 and 0xD65F03C0 not in before[:-1]
        for i, word in enumerate(before):
            raw = obj.file + base - obj.text + i * 4
            after = struct.unpack_from("<I", linked, exe.file + dest - exe.text + i * 4)[0]
            assert struct.unpack_from("<I", data, raw)[0] == word
            assert words[owner][i] == after
            if i in calls:
                callee = calls[i]
                assert word == 0x94000000 and after >> 26 == 37
                symbol, _, _, target = exe.symbols[callee]
                if not target:
                    target = exe.stubs[symbol]
                delta = ((after & 0x3FFFFFF) ^ 0x2000000) - 0x2000000
                assert dest + 4 * (i + delta) == target
                expected[base + 4 * i] = obj.symbols[callee][0]
                sites.add(raw)
            else:
                assert word >> 26 != 37 and after == word
        selected.update(obj.rel + 8 * i for i in range(first, first + count))
    assert selected == {off for off, _ in rows("relocations")}
    assert sites == {off for off, _ in rows("placeholders")}
    seen = set()
    for i in range(obj.count):
        off = obj.rel + 8 * i
        pc, info = struct.unpack_from("<II", data, off)
        j = bisect_right(starts, pc) - 1
        if j >= 0 and pc < ends[j]:
            if off not in selected or pc not in expected or pc in seen:
                raise ValueError("unaccounted relocation")
            assert info == 0x2D000000 | expected[pc]
            seen.add(pc)
    assert len(seen) == len(selected) == 37


@pytest.fixture(scope="module")
def files():
    path, bundle = os.getenv("FASTPQ_TEST_RLIB"), os.getenv("FASTPQ_TEST_BUNDLE")
    if not path or not bundle:
        pytest.skip("supply FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE")
    if path.endswith(".rlib"):
        members = subprocess.check_output(["ar", "-t", path], text=True).splitlines()
        (member,) = [s for s in members if s.endswith(".o")]
        data = subprocess.check_output(["ar", "-p", path, member])
    else:
        data = Path(path).read_bytes()
    linked = Path(bundle).read_bytes()
    return data, image(data, 1), linked, image(linked, 8)


def test_complete_relocation_table(files):
    data, obj, linked, exe = files
    assert (obj.count, len(data)) == (134686, 13194632)
    assert {r[1] for r in obj.symbols.values()} == {off for off, _ in rows("objectSymbols")}
    assert {r[1] for r in exe.symbols.values()} == {off for off, _ in rows("bundleSymbols")}
    for old, idx, new, name in rows("names"):
        assert obj.symbols[name][2] == old
        assert (exe.symbols[name][0], exe.symbols[name][2]) == (idx, new)
    check_relocations(*files)


def test_bundle_bounds(files):
    """Reject truncation of the proved sections or of the separate signature."""
    linked = files[2]
    for changed in (linked[:13418247], linked[:-1], linked + b"\0"):
        with pytest.raises(AssertionError):
            image(changed, 8)


def test_reject_extra_relocation_outside_capture(files):
    data, obj, linked, exe = files
    changed = bytearray(data)
    site = obj.symbols[next(original())[1]][3]
    assert obj.rel not in dict(rows("relocations"))
    struct.pack_into("<II", changed, obj.rel, site, 0x2D000000 | obj.symbols["_memcpy"][0])
    compare(changed, list(regions("object")))
    with pytest.raises(ValueError, match="unaccounted relocation"):
        check_relocations(changed, obj, linked, exe)


@pytest.mark.parametrize("kind", ["object", "bundle"])
def test_raw_capture_rejects_changed_bytes(files, kind):
    raw = files[0 if kind == "object" else 2]
    capture = list(regions(kind))
    compare(raw, capture)
    changed = bytearray(raw)
    for start, record in capture:
        for i in range(start, start + len(record)):
            changed[i] ^= 1
            with pytest.raises(ValueError, match="sparse capture differs"):
                compare(changed, capture)
            changed[i] ^= 1
