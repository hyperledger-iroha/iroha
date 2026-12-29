"""Set FASTPQ_DISPATCH_ITERATOR_RLIB and FASTPQ_DISPATCH_RLIB for data model and Core."""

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
def iterator():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_iterator")


@pytest.fixture(scope="module")
def sources(iterator):
    return [p.read_text(encoding="utf-8") for p in (iterator.LEAN, iterator.caller.CAPTURE)]


def test_retained(iterator, sources):
    iterator.check(*sources, iterator.RETAINED)
    result = subprocess.run([sys.executable, "-B", iterator.__file__, "--check"],
                            capture_output=True, text=True, check=True)
    assert "119 arm64 words and 6 BR26" in result.stdout


@pytest.mark.parametrize(("file", "old", "new"), [
    (0, "enumerateNextPC+16 then", "enumerateNextPC+20 then"),
    (0, "0x912043ea", "0x912083ea"),  # shift the buffer source
    (0, "0xf9417fe1", "0xf9417be1"),  # length from the wrong slot
    (0, "0x8b091108", "0x8b090d08"),  # halve the constructor stride
    (0, "0xf900091f", "0xf9000900"),  # initialize count from the pointer
    (0, "0x3d813900", "0x3d813d00"),  # vector copy destination
    (0, "0x893a74", "0x893a78"),
    (0, "0x7e9f74", "0x7e9f78"),
    (0, "0x91004108", "0x91002108"),  # eight-byte stride
    (0, "0x540000e0", "0x540000e1"),  # invert exhaustion test
    (0, "0xf9000128", "0xf9000528"),  # clobber end pointer
    (0, "0x91000528", "0x91000928"),  # advance index twice
    (0, "0x54000223", "0x54000222"),  # invert overflow test
    (0, "0xf90017ff", "0xf90013ff"),  # zero the wrong result
    (0, "0xf94017e1", "0xf94013e1"),  # return index as instruction
    (1, "0x9133c3e0", "0x9133e3e0"),  # meter passes a shifted iterator
])
def test_lean_drift(iterator, sources, file, old, new):
    altered = list(sources)
    assert old in altered[file]
    altered[file] = altered[file].replace(old, new, 1)
    with pytest.raises(ValueError, match="Lean"):
        iterator.check(*altered, iterator.RETAINED)


@pytest.mark.parametrize("key", [
    "sliceNext", "enumerateNext", "sliceIter", "iterNew", "enumerateInit", "intoIter"
])
def test_exact_owner_and_words(iterator, sources, key):
    item = iterator.RETAINED[key]
    size = 4 * len(item.words)
    image = bytearray(item.pc + size)
    struct.pack_into(f"<{len(item.words)}I", image, item.pc, *item.words)
    symbols = {item.owner: item.pc}
    calls = {item.pc + 4 * i: name for i, name in item.calls}
    assert iterator.extract(key, image, symbols, calls) == item
    with pytest.raises(ValueError, match="owner or PC"):
        iterator.extract(key, image, {item.owner + "suffix": item.pc}, calls)
    with pytest.raises(ValueError, match="extent"):
        iterator.extract(key, image, {**symbols, "__Rnext": item.pc + size - 4}, calls)
    image[item.pc + 8] ^= 1
    altered = iterator.extract(key, image, symbols, calls)
    with pytest.raises(ValueError, match="instruction words"):
        iterator.check(*sources, {**iterator.RETAINED, key: altered})


def test_meter_windows(iterator):
    base, size, owner = iterator.caller.SYMBOLS["meter"]
    with mmap.mmap(-1, base + size) as code:
        for key in iterator.CORE_KEYS:
            item = iterator.RETAINED[key]
            struct.pack_into(f"<{len(item.words)}I", code, item.pc, *item.words)
            calls = {item.pc + 4 * i: name for i, name in item.calls}
            assert iterator.extract(key, code, {owner: base}, calls) == item


@pytest.mark.parametrize(("key", "site"), [
    ("enumerateNext", 4), ("enumerateNext", 41), ("sliceIter", 2),
    ("meterSlice", 2), ("meterEnumerate", 3), ("meterEnumerate", 7),
])
def test_cross_object_relocation(iterator, sources, key, site):
    item = iterator.RETAINED[key]
    changed = tuple((i, name + "suffix" if i == site else name) for i, name in item.calls)
    with pytest.raises(ValueError, match="BR26"):
        iterator.check(*sources, {**iterator.RETAINED, key: replace(item, calls=changed)})


def test_wrong_archive(iterator, tmp_path):
    path = tmp_path / "other.rlib"
    path.write_bytes(b"unrelated")
    with pytest.raises(ValueError, match="archive SHA-256"):
        iterator.archive(path, path)


def test_pinned_archives(iterator):
    path = os.environ.get("FASTPQ_DISPATCH_ITERATOR_RLIB")
    core = os.environ.get("FASTPQ_DISPATCH_RLIB")
    if not path or not core:
        pytest.skip("set FASTPQ_DISPATCH_ITERATOR_RLIB and FASTPQ_DISPATCH_RLIB for the arm64 libraries")
    result = subprocess.run([sys.executable, "-B", iterator.__file__, "--rlib", path, "--core-rlib", core],
                            capture_output=True, text=True, check=True)
    assert iterator.ARCHIVE_SHA in result.stdout
    assert iterator.caller.native.ARCHIVE_SHA in result.stdout and iterator.caller.native.OBJECT_SHA in result.stdout
    for digest, _ in iterator.OBJECTS.values():
        assert digest in result.stdout
