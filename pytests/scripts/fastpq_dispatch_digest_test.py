"""Digest comparison replay for the retained and original arm64 members."""

from dataclasses import replace
import importlib
import mmap
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest

SUCCESS = "Matched 13 digest windows, 196 arm64 words and 14 BR26 sites, including 3 memcmp calls."


@pytest.fixture(scope="module")
def digest():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_digest")


@pytest.fixture(scope="module")
def source(digest):
    return digest.LEAN.read_text(encoding="utf-8")


def test_retained(digest, source):
    digest.check(source, digest.RETAINED)
    assert sorted(digest.SYMBOLS) == sorted(k for _, _, keys in digest.MEMBERS.values() for k in keys)
    assert len(digest.MEMBERS) == 3 and len(digest.ARCHIVES) == 2
    assert digest.EXTERNAL == {"memcmp": "_memcmp"}
    assert digest.SYMBOLS["origin"] == digest.caller.SYMBOLS["origin"]
    assert digest.SYMBOLS["entryHash"] == digest.caller.SYMBOLS["entryHash"]
    assert digest.SYMBOLS["txHash"][2] != digest.SYMBOLS["entryHash"][2]
    for label, first, last in (("entry", 100, 110), ("call", 113, 134), ("tx", 137, 153)):
        r = digest.RETAINED[label + "Prep"]
        assert r.owner == "origin" and r.pc == digest.SYMBOLS["origin"][0] + first*4
        assert len(r.words) == last-first+1 and r.calls[-1] == (last-first, label + "Ne")
    for suffix, size in (("Ne", 6), ("Eq", 32), ("Bytes", 9)):
        keys = [label + suffix for label in ("entry", "call", "tx")]
        assert len({digest.SYMBOLS[k][2] for k in keys}) == 3
        assert len({digest.RETAINED[k].words for k in keys}) == 1
        assert all(len(digest.RETAINED[k].words) == size for k in keys)
    assert digest.RETAINED["callPrep"].calls[0] == (11, "fromEntry")
    assert digest.RETAINED["txPrep"].calls[0] == (6, "txHash")
    proc = subprocess.run([sys.executable, "-B", digest.__file__, "--check"],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.strip() == SUCCESS


@pytest.mark.parametrize(("old", "new"), [
    ("0x8889988", "0x88898f0"),  # source of the transaction hash
    ("0x5284d6a9", "0x5284dac9"),  # entrypoint field reads the transaction field
    ("0x5284d28a", "0x5284d6aa"),  # call hash reads the entrypoint field
    ("0x5284dac9", "0x5284d6a9"),  # transaction field reads the entrypoint field
    ("0x390297e8", "0x39029be8"),  # tag aliases payload
    ("0x3c811020", "0x3c801020"),  # overwrite the low half
    ("0xd102e7a8", "0xd10267a8"),  # conversion result pointer
    ("0x3d800500", "0x3d800100"),  # conversion drops the upper half
    ("0x52000000", "0x52000400"),  # ne negation
    ("0x370001a8", "0x360001a8"),  # second Option test
    ("0x91000520", "0x91000120"),  # compare the left tag as data
    ("0x91000501", "0x91000901"),  # skip the first right-hand byte
    ("0x52800408", "0x52800208"),  # memcmp reads only 16 bytes
    ("0x1a9f17e0", "0x1a9f07e0"),  # invert memcmp result
])
def test_lean_drift(digest, source, old, new):
    assert old in source
    with pytest.raises(ValueError, match="Lean"):
        digest.check(source.replace(old, new, 1), digest.RETAINED)


@pytest.mark.parametrize(("key", "index", "wrong"), [
    ("entryPrep", 10, "txNe"), ("callPrep", 11, "entryHash"), ("callPrep", 21, "entryNe"),
    ("txPrep", 6, "entryHash"), ("txPrep", 16, "callNe"),
    ("entryNe", 2, "callEq"), ("callNe", 2, "txEq"), ("txNe", 2, "entryEq"),
    ("entryEq", 27, "txBytes"), ("callEq", 27, "entryBytes"), ("txEq", 27, "callBytes"),
    ("entryBytes", 4, "memcpy"), ("callBytes", 4, "memcpy"), ("txBytes", 4, "memcpy"),
])
def test_retargeted_call(digest, source, key, index, wrong):
    r = digest.RETAINED[key]
    calls = tuple((i, wrong if i == index else name) for i, name in r.calls)
    assert calls != r.calls
    with pytest.raises(ValueError, match="BR26 relocations"):
        digest.check(source, {**digest.RETAINED, key: replace(r, calls=calls)})


def test_missing_or_moved_window(digest, source):
    r = digest.RETAINED["entryBytes"]
    for changed in (replace(r, pc=r.pc+4), replace(r, owner="txBytes"),
                    replace(r, words=(0, *r.words[1:])), replace(r, words=r.words[:-1])):
        with pytest.raises(ValueError):
            digest.check(source, {**digest.RETAINED, "entryBytes": changed})
    with pytest.raises(ValueError, match="record set"):
        digest.check(source, {"entryBytes": r})


def test_extract_raw_relocation(digest, monkeypatch):
    # Exercise the member-level reader using nlist offsets into a string table.
    key = "callBytes"
    pc, size, name = digest.SYMBOLS[key]
    strings = name.encode() + b"\0_memcmp\0"
    nlist = struct.pack("<IBBHQ", 0, 15, 1, 0, pc)
    target = struct.pack("<IBBHQ", len(name)+1, 1, 0, 0, 0)
    reloc = struct.pack("<II", pc+16, 0x2D000001)
    with mmap.mmap(-1, pc+size) as code:
        struct.pack_into("<9I", code, pc, *digest.RETAINED[key].words)

        def read(relocations=reloc, symbols=nlist+target, data=strings):
            monkeypatch.setattr(digest, "tables", lambda raw: (code, relocations, symbols, 0, len(raw)))
            return digest.extract(data, (key,))

        assert read() == {key: digest.RETAINED[key]}
        with pytest.raises(ValueError, match="unexpected digest relocation"):
            read(reloc + reloc)
        with pytest.raises(ValueError, match="unexpected digest relocation"):
            read(struct.pack("<II", pc+16, 0x3D000001))
        with pytest.raises(ValueError, match="unknown digest BR26"):
            read(data=strings.replace(b"_memcmp", b"_memcpy"))
        with pytest.raises(ValueError, match="expected imported"):
            read(symbols=nlist + struct.pack("<IBBHQ", len(name)+1, 15, 1, 0, pc))
        with pytest.raises(ValueError, match="extent"):
            read(symbols=nlist + target + struct.pack("<IBBHQ", 0, 15, 1, 0, pc+4))
        with pytest.raises(ValueError, match="member symbols"):
            read(data=b"x" + strings[1:])


def test_wrong_archive(digest, tmp_path):
    path = tmp_path / "wrong.rlib"
    path.write_bytes(b"unrelated archive")
    with pytest.raises(ValueError, match="SHA-256 differs"):
        digest.archive(path, tmp_path)


@pytest.mark.parametrize("flag", ["--rlib", "--deps"])
def test_partial_archive_input(digest, flag, tmp_path):
    proc = subprocess.run([sys.executable, "-B", digest.__file__, "--check", flag, str(tmp_path)],
                          text=True, capture_output=True)
    assert proc.returncode == 2 and "requires both --rlib FILE and --deps DIR" in proc.stderr


def test_original_archives(digest):
    core = os.environ.get("FASTPQ_DISPATCH_RLIB")
    deps = os.environ.get("FASTPQ_DISPATCH_PROVIDER_DEPS")
    if not core or not deps:
        pytest.skip("set FASTPQ_DISPATCH_RLIB and FASTPQ_DISPATCH_PROVIDER_DEPS for archive replay")
    proc = subprocess.run([sys.executable, "-B", digest.__file__, "--check", "--rlib", core, "--deps", deps],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.splitlines()[-1] == SUCCESS
    for name, sha in digest.ARCHIVES.items():
        assert f"{name} archive SHA-256 {sha}" in proc.stdout
    for name, (_, sha, _) in digest.MEMBERS.items():
        assert f"{name} member SHA-256 {sha}" in proc.stdout
