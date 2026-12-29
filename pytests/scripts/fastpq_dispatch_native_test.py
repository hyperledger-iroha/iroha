"""Native adapter replay. Set FASTPQ_DISPATCH_RLIB for the pinned Core archive."""

from dataclasses import replace
import importlib
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def native():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_native")


@pytest.fixture(scope="module")
def lean(native):
    return native.LEAN.read_text(encoding="utf-8")


def test_retained(native, lean):
    assert native.check(lean, native.RETAINED) == (0x94006BC3, 0x97FFFA5A)
    result = subprocess.run([sys.executable, "-B", native.__file__, "--check"],
                            capture_output=True, text=True, check=True)
    assert "20 arm64 words and 2 adapter BR26" in result.stdout


@pytest.mark.parametrize(("old", "new"), [
    ("0x869a35c", "0x869a358"),
    ("0x86b527c", "0x86b5278"),
    ("0x86b3c04", "0x86b3c00"),
    ("0xd2800005", "0xd2800025"),
    ("0x52800049", "0x52800029"),
    ("0x94000000", "0x94000001"),
    ("entryPC+20 then relocate w pc profilePC", "entryPC+20 then relocate w pc policyPC"),
    ("profilePC+32 then relocate w pc policyPC", "profilePC+28 then relocate w pc policyPC"),
])
def test_lean_drift(native, lean, old, new):
    assert old in lean
    with pytest.raises(ValueError, match="Lean"):
        native.check(lean.replace(old, new, 1), native.RETAINED)


@pytest.mark.parametrize(("name", "calls"), [
    ("direct", ((5, "policy"),)),
    ("profile", ((8, "direct"),)),
    ("direct", ((4, "profile"),)),
    ("profile", ()),
    ("policy", ((19, "debit"),)),
    ("initial", ((2631, "context"), (2752, "attachment"))),
])
def test_relocation_binding(native, lean, name, calls):
    altered = replace(native.RETAINED[name], calls=calls)
    with pytest.raises(ValueError, match="BR26 relocations"):
        native.check(lean, {**native.RETAINED, name: altered})


@pytest.mark.parametrize("name", ["direct", "profile", "context", "debit", "attachment"])
def test_native_word_drift(native, lean, name):
    window = native.RETAINED[name]
    first, words = window.words[0]
    altered = replace(window, words=((first, (words[0] ^ 1, *words[1:])), *window.words[1:]))
    with pytest.raises(ValueError, match="words differ"):
        native.check(lean, {**native.RETAINED, name: altered})


def test_capture_and_ownership(native):
    # Compact the address space to exercise the Mach-O reader's output format
    # without loading a production object into every test process.
    code, symbols, calls, expected = bytearray(), {}, {}, {}
    for key, window in native.RETAINED.items():
        pc = len(code)
        symbols[native.SYMBOLS[key]] = pc
        expected[key] = replace(window, pc=pc)
        code.extend(bytes(window.size))
        for i, words in window.words:
            struct.pack_into(f"<{len(words)}I", code, pc + 4 * i, *words)
        for i, target in window.calls:
            calls[pc + 4 * i] = native.SYMBOLS[target]
    assert native.capture(bytes(code), symbols, calls) == expected
    with pytest.raises(ValueError, match="extent"):
        native.capture(bytes(code), {**symbols, "__Rextra": 4}, calls)
    with pytest.raises(ValueError, match="unrecognized BR26"):
        native.capture(bytes(code), symbols, {**calls, 20: "profile"})
    with pytest.raises(ValueError, match="missing"):
        native.capture(bytes(code), {}, calls)


def test_unknown_archive(native, tmp_path):
    path = tmp_path / "unrelated.rlib"
    path.write_bytes(b"ar")
    with pytest.raises(ValueError, match="archive SHA-256"):
        native.archive(path)


def test_core_archive(native):
    path = os.environ.get("FASTPQ_DISPATCH_RLIB")
    if not path:
        pytest.skip("set FASTPQ_DISPATCH_RLIB to the pinned iroha_core arm64 .rlib")
    result = subprocess.run([sys.executable, "-B", native.__file__, "--rlib", path],
                            capture_output=True, text=True, check=True)
    assert native.ARCHIVE_SHA in result.stdout and native.OBJECT_SHA in result.stdout
    assert "0x94006bc3, 0x97fffa5a" in result.stdout
