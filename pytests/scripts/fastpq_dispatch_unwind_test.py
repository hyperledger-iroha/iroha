"""Unwind callback replay. Set FASTPQ_DISPATCH_RLIB to rerun on the actual Core archive."""

from dataclasses import replace
import importlib
import mmap
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def unwind():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_unwind")


@pytest.fixture(scope="module")
def sources(unwind):
    return [p.read_text(encoding="utf-8") for p in (unwind.LEAN, unwind.caller.CAPTURE)]


def test_retained(unwind, sources):
    assert unwind.check(*sources, unwind.RETAINED) == {
        ("catching", 23): 0xD000FE40,
        ("catching", 24): 0x91136000,
        ("catching", 25): 0xD000FE82,
        ("catching", 26): 0x913F3042,
        ("catching", 27): 0x95EB34DB,
        ("doCall", 14): 0x955719EA,
        ("shim", 12): 0x96C9C528,
    }
    result = subprocess.run([sys.executable, "-B", unwind.__file__, "--check"],
                            capture_output=True, text=True, check=True)
    assert "155 arm64 words in 5 Lean regions" in result.stdout
    assert "16 BR26 sites and 4 PAGE21/PAGEOFF12 relocations" in result.stdout


@pytest.mark.parametrize(("index", "original", "replacement"), [
    (0, "0x2d42f3c", "0x2d42f40"),
    (0, "0x90000002", "0x90000000"),  # second ADRP targets X2
    (0, "0x91000042", "0x91000002"),  # ADD uses the same base
    (0, "0xd63f0100", "0xd63f0120"),  # BLR callback in X8
    (0, "0xf94007e8", "0xf94003e8"),  # landing pad reloads doCatch
    (0, "0x37000260", "0x36000260"),  # branch on unwind result
    (0, "0x910383e8", "0x910303e8"),  # doCall result buffer
    (0, "0xf9000528", "0xf9000128"),  # doCatch second output word
    (0, "0xa2d2cb8", "0xa2d2cbc"),
    (0, "catchingPC+84", "catchingPC+108"),  # ___rust_try is not memcpy
    (0, "doCallPC+104", "doCallPC+84"),
    (0, "shimPC+36", "shimPC+48"),
    (1, "0x5544188", "0x554418c"),
    (1, "0x95190c", "0x951910"),
])
def test_lean_drift(unwind, sources, index, original, replacement):
    changed = list(sources)
    assert original in changed[index]
    changed[index] = changed[index].replace(original, replacement, 1)
    with pytest.raises(ValueError, match="Lean"):
        unwind.check(*changed, unwind.RETAINED)


@pytest.mark.parametrize(("key", "site", "target"), [
    ("catching", 11, "rustTry"), ("catching", 27, "memcpy"), ("catching", 45, "cleanup"),
    ("doCall", 14, "thunk"), ("doCall", 30, "shim"), ("doCatch", 5, "cannotUnwind"),
    ("doCatch", 9, "cleanup"), ("shim", 9, "thunk"), ("shim", 12, "doCall"),
])
def test_redirect_call(unwind, sources, key, site, target):
    r = unwind.RETAINED[key]
    calls = tuple((i, target if i == site else name) for i, name in r.calls)
    assert r.calls != calls
    with pytest.raises(ValueError, match="BR26"):
        unwind.check(*sources, {**unwind.RETAINED, key: replace(r, calls=calls)})


@pytest.mark.parametrize("site", [23, 24, 25, 26])
def test_redirect_callback(unwind, sources, site):
    r = unwind.RETAINED["catching"]
    pages = tuple((i, flag, ("doCatch" if name == "doCall" else "doCall") if i == site else name)
                  for i, flag, name in r.pages)
    with pytest.raises(ValueError, match="callback"):
        unwind.check(*sources, {**unwind.RETAINED, "catching": replace(r, pages=pages)})


def test_adrp_signed_range(unwind):
    args = (0, 0x90000000, 0x91000000)
    assert unwind.materialize(1 << 32, 0, *args) == (0x90800000, 0x91000000)
    assert unwind.materialize(0, (1 << 32)-1, *args) == (0xF07FFFE0, 0x913FFC00)
    with pytest.raises(ValueError, match="out of range"):
        unwind.materialize(0, 1 << 32, *args)
    with pytest.raises(ValueError, match="register"):
        unwind.materialize(0, 4, 2, 0x90000002, 0x91000002)


@pytest.fixture
def object_tables(unwind):
    """A sparse Mach-O fixture exercises the raw relocation parser without an archive."""
    caller = unwind.caller
    defined = {**unwind.SYMBOLS, "life": caller.SYMBOLS["life"], "caller": caller.SYMBOLS["caller"]}
    regions = {**unwind.RETAINED, "lifeCatch": caller.RETAINED["lifeCatch"], "thunk": caller.RETAINED["thunk"]}
    size = max(pc+n for pc, n, _ in defined.values())
    raw, rel, sym, strings = 16384, 256, 512, 1024
    with mmap.mmap(-1, raw+size) as obj:
        names, seen = {}, {}
        text = bytearray(b"\0")

        def add_symbol(key, name, pc, imported=False):
            names[key] = len(names)
            struct.pack_into("<IBBHQ", obj, sym+16*names[key], len(text),
                             1 if imported else 14, 0 if imported else 1, 0, pc)
            text.extend(name.encode() + b"\0")

        for key, (pc, length, name) in defined.items():
            add_symbol(key, name, pc)
            add_symbol(key+".end", key+".end", pc+length)
        for key, name in unwind.EXTERNAL.items():
            add_symbol(key, name, 0, True)
        obj[strings:strings+len(text)] = text
        for key, r in regions.items():
            struct.pack_into(f"<{len(r.words)}I", obj, raw+r.pc, *r.words)
            sites = [(i, unwind.BR26, name) for i, name in r.calls] + list(getattr(r, "pages", ()))
            for i, flag, target in sites:
                loc = rel + len(seen)*8
                target = "catchUnwind" if target == "catch" else target
                struct.pack_into("<II", obj, loc, r.pc+i*4, (flag << 24) | names[target])
                seen[key, i] = loc
        assert rel+8*len(seen) <= sym and sym+16*len(names) <= strings and strings+len(text) <= raw
        struct.pack_into("<8I", obj, 0, 0xfeedfacf, 0x100000c, 0, 1, 2, 176, 0, 0)
        struct.pack_into("<II56xI", obj, 32, 0x19, 152, 1)
        struct.pack_into("<16s16sQQ4I", obj, 104, b"__text", b"__TEXT", 0, size, raw, 2, rel, len(seen))
        struct.pack_into("<6I", obj, 184, 2, 24, sym, len(names), strings, len(text))
        yield obj, seen, names


def test_extract_raw(unwind, object_tables):
    obj, seen, names = object_tables
    assert unwind.extract(obj) == unwind.RETAINED
    loc = seen["catching", 23]
    struct.pack_into("<I", obj, loc+4, (0x3c << 24) | names["doCall"])  # missing pcrel
    with pytest.raises(ValueError, match="unexpected unwind relocation"):
        unwind.extract(obj)
    struct.pack_into("<I", obj, loc, unwind.RETAINED["catching"].pc + 23*4 + 1)
    with pytest.raises(ValueError, match="unaligned"):
        unwind.extract(obj)


def test_raw_symbol_indices(unwind, object_tables, sources):
    obj, seen, names = object_tables
    struct.pack_into("<I", obj, seen["catching", 24]+4, (unwind.PAGEOFF12 << 24) | names["doCatch"])
    with pytest.raises(ValueError, match="callback"):
        unwind.check(*sources, unwind.extract(obj))
    struct.pack_into("<I", obj, seen["lifeCatch", 17]+4, (unwind.BR26 << 24) | names["thunk"])
    with pytest.raises(ValueError, match="handoff"):
        unwind.extract(obj)


def test_archive_digest(unwind, tmp_path):
    path = tmp_path / "wrong.rlib"
    path.write_bytes(b"wrong library")
    with pytest.raises(ValueError, match="archive SHA-256"):
        unwind.archive(path)


def test_original_archive(unwind):
    path = os.environ.get("FASTPQ_DISPATCH_RLIB")
    if not path:
        pytest.skip("set FASTPQ_DISPATCH_RLIB to the pinned arm64 Core library")
    result = subprocess.run([sys.executable, "-B", unwind.__file__, "--rlib", path],
                            capture_output=True, text=True, check=True)
    assert unwind.caller.native.ARCHIVE_SHA in result.stdout
    assert unwind.caller.native.OBJECT_SHA in result.stdout
    assert "0x95eb34db 0x955719ea 0x96c9c528" in result.stdout
    assert "0xd000fe40 0x91136000 0xd000fe82 0x913f3042" in result.stdout
