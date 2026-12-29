"""Check the 32-byte comparison provider, including signed branches and the index literal."""

import importlib
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest


@pytest.fixture(scope="module")
def memcmp():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_memcmp")


@pytest.fixture(scope="module")
def source(memcmp):
    return memcmp.LEAN.read_text(encoding="utf-8")


def test_retained(memcmp, source):
    data = memcmp.check(source)
    assert len(data) == 156 and data[:16] == bytes(range(16))
    assert struct.unpack_from("<I", data, 16)[0] == 0xF1004042
    result = subprocess.run([sys.executable, "-B", memcmp.__file__, "--check"],
                            text=True, capture_output=True, check=True)
    assert result.stdout.strip() == (
        f"Matched 35 arm64e memcmp words and 16 literal bytes. SHA-256 {memcmp.WINDOW_SHA}")


@pytest.mark.parametrize(("old", "new", "error"), [
    ("0x1170", "0x1174", "text bounds"),
    ("0x920", "0x930", "text bounds"),
    ("0x86c8", "0x86c4", "text bounds"),
    ("13, 14, 15", "13, 15, 14", "literal"),
    ("0x54000443", "0x54000423", "PC-relative target"),
    ("0x54000200", "0x54000220", "PC-relative target"),
    ("0x340001a3", "0x34000183", "PC-relative target"),
    ("0x54ffff28", "0x540000e8", "PC-relative target"),
    ("0x34000063", "0x34000043", "PC-relative target"),
    ("0x9cfffc40", "0x9cfffc60", "PC-relative target"),
    ("0x3cc10400", "0x3cc08400", "word mismatch"),
    ("0x6e218c01", "0x6e208c01", "word mismatch"),
    ("0x6e31a820", "0x6e31a821", "word mismatch"),
    ("0x4ea01c21", "0x4ea01c20", "word mismatch"),
    ("0x38636821", "0x38636801", "word mismatch"),
    ("0xcb010000", "0xcb000020", "word mismatch"),
    ("0xd65f03c0,", "", "35 Lean"),
    ("def literal", "def order", "declarations"),
])
def test_lean_drift(memcmp, source, old, new, error):
    assert old in source
    with pytest.raises(ValueError, match=error):
        memcmp.check(source.replace(old, new, 1))


def test_binding(memcmp):
    base = 0x180000000
    entry = base + memcmp.ENTRY
    info = memcmp.DlInfo(memcmp.LIBRARY, base, memcmp.SYMBOL, entry)
    memcmp.binding(entry, info)
    with pytest.raises(ValueError, match="entry"):
        memcmp.binding(entry+4, info)
    info.address = entry + 4
    with pytest.raises(ValueError, match="entry"):
        memcmp.binding(entry+4, info)
    info.address = entry
    info.path = b"/usr/lib/libSystem.B.dylib"
    with pytest.raises(ValueError, match="provider"):
        memcmp.binding(entry, info)
    info.path = memcmp.LIBRARY
    info.name = b"_platform_memmove"
    with pytest.raises(ValueError, match="provider"):
        memcmp.binding(entry, info)


@pytest.fixture
def image(memcmp):
    """Represent the shared-cache file offset independently of the VM address."""
    data = bytearray(memcmp.TEXT_START)
    struct.pack_into("<8I", data, 0, 0xFEEDFACF, 0x100000C, 0x80000002, 6, 3, 248, 0, 0)
    struct.pack_into("<II16s4Q4I", data, 32, 0x19, 152, b"__TEXT", 0x180000000, 0x9000,
                     0x5000000, 0x9000, 5, 5, 1, 0)
    struct.pack_into("<16s16sQQI", data, 104, b"__text", b"__TEXT", 0x180000920,
                     0x86C8-0x920, 0x5000920)
    struct.pack_into("<II16s", data, 184, 0x1B, 24, memcmp.UUID)
    struct.pack_into("<6I48s", data, 208, 0xD, 72, 24, 0, 0, 0, memcmp.LIBRARY)
    memcmp.check_image(data)
    return data


@pytest.mark.parametrize(("index", "error"), [
    (8, "arm64e"), (16, "missing or duplicate"), (36, "load command size"),
    (92, "protections"), (96, "section count"), (120, "__text range"),
    (136, "__text range"), (144, "__text range"), (152, "__text range"),
    (192, "UUID"), (232, "install name"),
])
def test_macho_drift(memcmp, image, index, error):
    image[index] ^= 1
    with pytest.raises(ValueError, match=error):
        memcmp.check_image(image)


def test_edited_text(memcmp, source):
    window = memcmp.check(source)
    data = bytearray(memcmp.TEXT_END - memcmp.TEXT_START)
    entry = memcmp.ENTRY - memcmp.TEXT_START
    data[entry-16:entry+140] = window
    with pytest.raises(ValueError, match="__text differs"):
        memcmp.check_text(data, window)
    for i in (-16, 0, 139):
        data[entry+i] ^= 1
        with pytest.raises(ValueError, match="memcmp bytes"):
            memcmp.check_text(data, window)
        data[entry+i] ^= 1


def test_bad_comparator(memcmp):
    with pytest.raises(ValueError, match="first mismatch 31"):
        memcmp.calls(lambda left, right, length: 0)


def test_llvm_drift(memcmp, source, monkeypatch):
    words = memcmp.check(source)
    rows = [f"{op} ; encoding: [{', '.join(map(hex, words[16+4*i:20+4*i]))}]"
            for i, op in enumerate(memcmp.INSTRUCTIONS)]
    result = subprocess.CompletedProcess([], 0, "\n".join(rows), "")
    monkeypatch.setattr(memcmp.subprocess, "run", lambda *_args, **_kwargs: result)
    memcmp.disassemble(words, "llvm-mc")
    result.stdout = "\n".join(rows).replace("b.hi #-28", "b.hi #28")
    with pytest.raises(ValueError, match="LLVM operands differ at 15"):
        memcmp.disassemble(words, "llvm-mc")
    result.stdout = "\n".join(rows).replace("0x42", "0x43", 1)
    with pytest.raises(ValueError, match="LLVM encoding differs at 0"):
        memcmp.disassemble(words, "llvm-mc")


def test_live(memcmp):
    if os.environ.get("FASTPQ_DISPATCH_MEMCMP_LIVE") != "1":
        pytest.skip("set FASTPQ_DISPATCH_MEMCMP_LIVE=1 on the pinned arm64e host with llvm-mc")
    result = subprocess.run([sys.executable, "-B", memcmp.__file__, "--check", "--live", "--llvm"],
                            text=True, capture_output=True, check=True)
    lines = result.stdout.splitlines()
    assert lines[1] == "memcmp -> _platform_memcmp at /usr/lib/system/libsystem_platform.dylib+0x1170"
    assert lines[2] == f"UUID {memcmp.UUID.hex()} __text SHA-256 {memcmp.TEXT_SHA}"
    assert lines[3].startswith("Matched 16640 memcmp calls")
    assert lines[4] == "0x1170 f1004042 subs x2, x2, #16"
    assert lines[-2] == "0x11f8 d65f03c0 ret"
    assert lines[-1].startswith("LLVM matched all 35 instructions")
