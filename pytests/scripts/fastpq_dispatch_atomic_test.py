"""Cross-check arm64 Once publication, wait and unwind windows in libstd."""

import importlib
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest

SUCCESS = ("Matched 7 Once windows, 234 arm64 words, 13 BR26 sites, "
           "3 indirect calls and 12 thread setup relocations.")


@pytest.fixture(scope="module")
def atomic():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_atomic")


def test_retained(atomic):
    proc = subprocess.run([sys.executable, "-B", atomic.__file__, "--check"],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.strip() == SUCCESS
    plan = atomic.relocation_plan()
    force = atomic.RETAINED["onceForce"]
    assert plan[force.pc + 16*4] == [(atomic.BR26, "onceWait")]
    assert plan[atomic.RETAINED["onceUnwind"].pc + 8] == [(atomic.BR26, "oncePoison")]
    wait = atomic.RETAINED["onceWait"]
    assert plan[wait.pc + 108] == [(atomic.ADDEND, 56), (atomic.PAGE21, "globals")]


@pytest.mark.parametrize(("old", "new"), [
    ("0x16ee4", "0x16ee8"),        # move Once::call
    ("0xf8bfc008", "0xf9400008"),  # remove initial acquire
    ("0x370003e1", "0x360003e1"),  # reverse force condition
    ("0x927ef50a", "0x927df10a"),  # change queue mask
    ("0xc8eb7e6a", "0xc8ab7e6a"),  # drop claim acquire
    ("0x54fffec3", "0x54fffee3"),  # wrong retry edge
    ("0xf94012a8", "0xf9400ea8"),  # vtable offset 24 in place of 32
    ("0xf9000bff", "0xf9000be8"),  # wrong completion state
    ("0xf8e88268", "0xf8a88268"),  # remove publication release
    ("0x089ffd13", "0x39000113"),  # signal without release
    ("0x38738108", "0x38338108"),  # unpark without release
    ("0xc8eafe69", "0xc8ea7e69"),  # enqueue without release
    ("0x194183e8", "0x394063e8"),  # poll without acquire
    ("0x3500018a", "0x3400018a"),  # reverse poison handling
    ("0xf8bfc274", "0xf9400274"),  # remove post-wakeup acquire
    ("0xf8e98108", "0xf8a98108"),  # remove unwind release
])
def test_lean_drift(atomic, old, new):
    source = atomic.LEAN.read_text(encoding="utf-8")
    assert old in source
    with pytest.raises(ValueError, match="Lean"):
        atomic.check(source.replace(old, new, 1))


@pytest.fixture
def object_tables(atomic, monkeypatch):
    """Isolate relocation and symbol checks from the archive digest guard."""
    code = bytearray(0x42000)
    for region in atomic.RETAINED.values():
        struct.pack_into(f"<{len(region.words)}I", code, region.pc, *region.words)
    strings = bytearray(b"\0")
    symbols = bytearray()
    names = list(atomic.SYMBOLS)
    for ty, sec, addr, name in atomic.SYMBOLS.values():
        symbols.extend(struct.pack("<IBBHQ", len(strings), ty, sec, 0, addr))
        strings.extend(name.encode() + b"\0")
    for owner, size in atomic.SIZES.items():
        stop = atomic.SYMBOLS[owner][2] + size
        symbols.extend(struct.pack("<IBBHQ", 0, 14, 1, 0, stop))

    relocs = bytearray()
    for pc, steps in atomic.relocation_plan().items():
        for kind, item in steps:
            index = names.index(item) if isinstance(item, str) else item
            relocs.extend(struct.pack("<II", pc, (kind << 24) | index))
    monkeypatch.setattr(atomic, "tables", lambda data: (code, relocs, symbols, 0, len(data)))
    atomic.check_member(bytes(strings))
    return bytes(strings), symbols, code, relocs


def test_wrong_local_binding(atomic, object_tables):
    strings, _, _, relocs = object_tables
    # The first BL is from Once::call to its private wait helper.
    assert struct.unpack_from("<I", relocs, 0)[0] == atomic.RETAINED["onceForce"].pc + 64
    struct.pack_into("<I", relocs, 4, (atomic.BR26 << 24) | list(atomic.SYMBOLS).index("onceCall"))
    with pytest.raises(ValueError, match="relocation plan"):
        atomic.check_member(strings)


@pytest.mark.parametrize("problem", ["missing", "duplicate", "misaligned", "index", "value", "order"])
def test_bad_relocation(atomic, object_tables, problem):
    strings, _, _, relocs = object_tables
    # The last two records are the addend and page-offset operand for globals.
    pc, info = struct.unpack_from("<II", relocs, len(relocs)-16)
    assert info == 0xa4000038
    if problem == "missing":
        del relocs[-16:-8]
    elif problem == "duplicate":
        relocs.extend(relocs[-8:])
    elif problem == "misaligned":
        struct.pack_into("<I", relocs, len(relocs)-16, pc+1)
    elif problem == "index":
        struct.pack_into("<I", relocs, len(relocs)-4, 0x4cffffff)
    elif problem == "value":
        struct.pack_into("<I", relocs, len(relocs)-12, info+8)
    else:
        relocs[-16:] = relocs[-8:] + relocs[-16:-8]
    with pytest.raises(ValueError, match="relocation"):
        atomic.check_member(strings)


def test_changed_member(atomic, object_tables):
    strings, symbols, code, _ = object_tables
    with pytest.raises(ValueError, match="missing or duplicate"):
        atomic.check_member(strings.replace(b"4Once4call", b"4Once4fail"))
    symbols[4] ^= 1
    with pytest.raises(ValueError, match="wrong Once symbol"):
        atomic.check_member(strings)
    symbols[4] ^= 1
    code[atomic.RETAINED["onceWake"].pc + 40] ^= 1
    with pytest.raises(ValueError, match="onceWake words"):
        atomic.check_member(strings)


def test_archive_hash(atomic, tmp_path):
    (tmp_path / atomic.ARCHIVE).write_bytes(b"wrong archive")
    with pytest.raises(ValueError, match="archive SHA-256"):
        atomic.archive(tmp_path)


def test_stdlib(atomic):
    path = os.environ.get("FASTPQ_DISPATCH_STDLIB")
    if not path:
        pytest.skip("set FASTPQ_DISPATCH_STDLIB to the pinned Rust target library directory")
    proc = subprocess.run([sys.executable, "-B", atomic.__file__, "--check", "--stdlib", path],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.splitlines() == [
        f"{atomic.ARCHIVE} archive SHA-256 {atomic.ARCHIVE_SHA}",
        f"{atomic.MEMBER} member SHA-256 {atomic.MEMBER_SHA}",
        SUCCESS,
    ]
