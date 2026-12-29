"""Replay the compiled return of cached external and signed transaction identities."""

from dataclasses import replace
import importlib
import mmap
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest


SUCCESS = "Matched 6 return windows, 72 arm64 words and 6 BR26 sites plus the shared 5-word conversion."


@pytest.fixture(scope="module")
def expect():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_expect")


@pytest.fixture(scope="module")
def sources(expect):
    return expect.LEAN.read_text(encoding="utf-8"), expect.digest.LEAN.read_text(encoding="utf-8")


def test_retained(expect, sources):
    expect.check(*sources, expect.RETAINED)
    assert sorted(expect.SYMBOLS) == sorted(k for _, _, keys in expect.MEMBERS.values() for k in keys)
    assert expect.SYMBOLS["fromEntry"] != expect.SYMBOLS["asTx"]
    assert expect.RETAINED["fromEntry"] == expect.digest.RETAINED["fromEntry"]
    assert sum(len(r.words) for k, r in expect.RETAINED.items() if k != "fromEntry") == 72
    assert sum(len(r.calls) for r in expect.RETAINED.values()) == 6
    ret = expect.RETAINED["expectReturn"]
    base = expect.SYMBOLS["result"][0]
    assert (ret.pc, ret.pc + len(ret.words)*4) == (base + 28*4, base + 37*4)
    proc = subprocess.run([sys.executable, "-B", expect.__file__, "--check"],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.strip() == SUCCESS


@pytest.mark.parametrize(("old", "new"), [
    ("0x88898f0", "0x8889988"),  # entry and signed identities are different callers
    ("0x888991c", "0x8889968"),  # bypass the result handling
    ("0x7103fd08", "0x7103f908"),  # compare the tag to 254
    ("0x37000048", "0x36000048"),  # choose the error path
    ("0x1400000f", "0x1400000e"),  # land one slot before the result copy
    ("0x2786b0", "0x2786ac"),  # shift the result window
    ("0x3cc01120", "0x3cc00120"),  # include the tag as a digest byte
    ("0x3cc11120", "0x3cc01120"),  # duplicate the low half
    ("0x3c9f03a0", "0x3c9e03a0"),  # alias the two spill slots
    ("0x9100c3e8", "0x910043e8"),  # overwrite the entrypoint buffer
    ("0x3d800500", "0x3d800100"),  # lose half the converted hash
])
def test_lean_drift(expect, sources, old, new):
    source, shared = sources
    assert old in source
    with pytest.raises(ValueError, match="Lean"):
        expect.check(source.replace(old, new, 1), shared, expect.RETAINED)


def test_shared_conversion(expect, sources):
    source, shared = sources
    with pytest.raises(ValueError, match="Lean fromEntry"):
        expect.check(source, shared.replace("0x3d800500", "0x3d800100"), expect.RETAINED)


@pytest.mark.parametrize(("key", "index", "target"), [
    ("entryHash", 2, "memo"), ("txHash", 5, "memo"), ("txHash", 13, "asTx"),
    ("txHash", 16, "fromEntry"), ("expectEntry", 6, "result"), ("expectEntry", 15, "memo"),
])
def test_wrong_target(expect, sources, key, index, target):
    r = expect.RETAINED[key]
    changed = replace(r, calls=tuple((i, target if i == index else t) for i, t in r.calls))
    assert r != changed
    with pytest.raises(ValueError, match="record differs"):
        expect.check(*sources, {**expect.RETAINED, key: changed})


def test_missing_window(expect, sources):
    with pytest.raises(ValueError, match="return record set"):
        expect.check(*sources, {k: r for k, r in expect.RETAINED.items() if k != "expectReturn"})


def test_raw_calls_and_page_operands(expect, monkeypatch):
    # Compact symbol and relocation tables against the exact PCs of both
    # local functions, one import and the two pairs of diagnostic operands.
    strings = bytearray()
    symbols = bytearray()

    def symbol(name, ty, section, addr):
        symbols.extend(struct.pack("<IBBHQ", len(strings), ty, section, 0, addr))
        strings.extend(name.encode() + b"\0")

    for key in ("expectEntry", "memo", "result"):
        pc, _, name = expect.SYMBOLS[key]
        if key == "result":
            symbol(name, 1, 0, 0)
        else:
            symbol(name, 14, 1, pc)
    for _, section, addr, name in expect.PAGES:
        symbol(name, 14, section, addr)
    r = expect.RETAINED["expectEntry"]
    end = expect.SYMBOLS["memo"][0] + expect.SYMBOLS["memo"][1]
    slots = [(6, 0x2D000001), (15, 0x2D000002), (9, 0x3D000003), (10, 0x4C000003),
             (13, 0x3D000004), (14, 0x4C000004)]
    with mmap.mmap(-1, end) as code:
        struct.pack_into("<19I", code, r.pc, *r.words)

        def read(entries=slots, names=strings, syms=symbols):
            rel = b"".join(struct.pack("<II", r.pc + i*4, v) for i, v in entries)
            monkeypatch.setattr(expect, "tables", lambda raw: (code, rel, syms, 0, len(raw)))
            expect.check_member(bytes(names), ("expectEntry", "memo"), expect.RETAINED)

        read()
        for index, value, error in (
            (0, 0x2D000000, "wrong local"), (1, 0x2D000001, "wrong imported"),
            (2, 0x3D000004, "wrong diagnostic"), (3, 0x3D000003, "invalid return"),
            (4, 0x3D0000FF, "invalid return"), (5, 0x4C000003, "wrong diagnostic"),
        ):
            changed = slots.copy()
            changed[index] = slots[index][0], value
            with pytest.raises(ValueError, match=error):
                read(changed)
        with pytest.raises(ValueError, match="unexpected or duplicate"):
            read(slots + slots)
        with pytest.raises(ValueError, match="missing return relocation"):
            read(slots[:-1])
        with pytest.raises(ValueError, match="missing return symbol"):
            read(names=b"x" + strings[1:])
        with pytest.raises(ValueError, match="extent differs"):
            read(syms=symbols + struct.pack("<IBBHQ", 0, 14, 1, 0, r.pc + 4))
        code[r.pc] ^= 1
        with pytest.raises(ValueError, match="return words differ"):
            read()


def test_wrong_archive(expect, tmp_path):
    core = tmp_path / "unrelated.rlib"
    core.write_bytes(b"unrelated")
    with pytest.raises(ValueError, match="SHA-256 differs"):
        expect.archive(core, tmp_path)


@pytest.mark.parametrize("flag", ["--rlib", "--deps"])
def test_partial_arguments(expect, tmp_path, flag):
    proc = subprocess.run([sys.executable, "-B", expect.__file__, "--check", flag, str(tmp_path)],
                          capture_output=True, text=True)
    assert proc.returncode == 2 and "requires both --rlib FILE and --deps DIR" in proc.stderr


def test_original_archives(expect):
    core = os.environ.get("FASTPQ_DISPATCH_RLIB")
    deps = os.environ.get("FASTPQ_DISPATCH_PROVIDER_DEPS")
    if not core or not deps:
        pytest.skip("set FASTPQ_DISPATCH_RLIB and FASTPQ_DISPATCH_PROVIDER_DEPS for archive replay")
    proc = subprocess.run([sys.executable, "-B", expect.__file__, "--check", "--rlib", core, "--deps", deps],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.splitlines()[-1] == SUCCESS
    for name, sha in expect.digest.ARCHIVES.items():
        assert f"{name} archive SHA-256 {sha}" in proc.stdout
    for member, (_, sha, _) in expect.MEMBERS.items():
        assert f"{member} member SHA-256 {sha}" in proc.stdout
