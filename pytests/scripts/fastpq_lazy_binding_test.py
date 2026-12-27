"""Replay NativeLoading.lean against the unexecuted FASTPQ_TEST_BUNDLE."""

import ast
import importlib
import os
from pathlib import Path
import re
import struct

import pytest


ROOT = Path(__file__).resolve().parents[2]
SECURITY = ROOT / "formal/lean/Fastpq/Security"
LEAN = (SECURITY / "NativeLoading.lean").read_text(encoding="utf-8")


def literal(name):
    """The captured tables contain only lists, tuples and integer literals."""
    body = LEAN.split(f"def {name} :", 1)[1].split(":=", 1)[1].split("\n\n", 1)[0]
    return ast.literal_eval(body.strip())


def cases(name):
    body = LEAN.split(f"def {name} :", 1)[1].split("\n\n", 1)[0]
    return {key: ast.literal_eval(value) for key, value in re.findall(r"\| \.(\w+) => (.+)", body)}


def test_native_import_identity():
    """Run even without a bundle. Keep the capture tied to LinkImage."""
    linked = (SECURITY / "LinkImage.lean").read_text(encoding="utf-8")
    stubs = re.findall(r"-- stub (\S+)\s+\((\d+), (\d+),", linked)
    labels, addresses, ids = cases("label"), cases("stub"), cases("idOf")
    assert len(stubs) == len(labels) == 3
    assert set(stubs) == {(v, str(addresses[k]), str(ids[k])) for k, v in labels.items()}
    assert {row[0] for row in literal("initial")} == set(cases("pointer").values())
    assert {row[3] for row in literal("helpers")} == {r for r, _ in literal("streams")}


def captured_regions(data):
    """Read the file layout independently of the sparse Lean address lookup."""
    offset = 32
    tables, sections, dylibs = {}, {}, []
    for _ in range(struct.unpack_from("<I", data, 16)[0]):
        cmd, size = struct.unpack_from("<II", data, offset)
        if cmd == 0x19:  # LC_SEGMENT_64
            count = struct.unpack_from("<I", data, offset + 64)[0]
            for j in range(count):
                start = offset + 72 + 80 * j
                name, _, addr, length, raw = struct.unpack_from("<16s16sQQI", data, start)
                flags, first, width = struct.unpack_from("<III", data, start + 64)
                sections[name.rstrip(b"\0")] = (addr, length, raw, flags & 255, first, width)
        elif cmd in (2, 11, 0x80000022):
            assert cmd not in tables
            tables[cmd] = offset
        elif cmd == 12:  # LC_LOAD_DYLIB
            start = offset + struct.unpack_from("<I", data, offset + 8)[0]
            dylibs.append(data[start:data.index(b"\0", start, offset + size)])
        offset += size
    assert dylibs == [b"/usr/lib/libSystem.B.dylib"]
    assert sections[b"__stubs"] == (0x3B8DDC, 0x55C8, 0x3B8DDC, 8, 0, 12)
    assert sections[b"__la_symbol_ptr"] == (0x514000, 0x3930, 0x514000, 7, 1849, 0)
    assert sections[b"__got"] == (0x513AA8, 0x98, 0x513AA8, 6, 1830, 0)
    assert sections[b"__stub_helper"][:3] == (0x3BE3A4, 0x55E0, 0x3BE3A4)
    sym, count, strings, size = struct.unpack_from("<4I", data, tables[2] + 8)
    indirect, entries = struct.unpack_from("<II", data, tables[11] + 56)
    lazy, extent = struct.unpack_from("<II", data, tables[0x80000022] + 32)
    assert lazy == 5406952
    for key, index in [*cases("symbolIndex").items(), ("binder", 23104)]:
        assert index < count
        name = struct.unpack_from("<I", data, sym + 16 * index)[0]
        expected = "dyld_stub_binder" if key == "binder" else cases("label")[key]
        symbol = expected.encode("ascii") + b"\0"
        assert name + len(symbol) <= size
        yield strings + name, symbol
    for i, index in literal("indirect"):
        assert i < entries
        yield indirect + 4 * i, struct.pack("<I", index)
    for table in ("veneers", "helpers"):
        for address, a, b, c in literal(table):
            yield address, struct.pack("<III", a, b, c)
    for address, helper in literal("initial"):
        yield address, struct.pack("<Q", helper)
    for record, program in literal("streams"):
        assert record + len(program) <= extent
        yield lazy + record, bytes(program)


@pytest.fixture
def capture(monkeypatch):
    path = os.environ.get("FASTPQ_TEST_BUNDLE")
    if not path:
        pytest.skip("set FASTPQ_TEST_BUNDLE to the linked arm64 bundle")
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    data = Path(path).read_bytes()
    image = importlib.import_module("fastpq_link").linked(data)
    for key, name in cases("label").items():
        assert image.stubs[name] == cases("stub")[key]
    return data, list(captured_regions(data))


def compare(data, regions):
    for offset, expected in regions:
        if data[offset:offset + len(expected)] != expected:
            raise ValueError(f"native capture differs at {offset:#x}")


def test_native_capture(capture):
    compare(*capture)


def test_native_capture_rejects_each_changed_byte(capture):
    data, regions = capture
    compare(data, regions)
    changed = bytearray(data)
    for start, expected in regions:
        for offset in range(start, start + len(expected)):
            changed[offset] ^= 1
            with pytest.raises(ValueError, match="native capture differs"):
                compare(changed, regions)
            changed[offset] ^= 1
