"""Guard the entrypoint memo hot path and its three cross-member calls."""

from dataclasses import replace
import importlib
import mmap
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest

SUCCESS = "Matched 9 memo windows, 91 arm64 words and 3 imported BR26 sites."


@pytest.fixture(scope="module")
def memo():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_memo")


def test_retained(memo):
    assert sorted(memo.SYMBOLS) == sorted(k for _, _, k in memo.MEMBERS.values())
    assert len(memo.MEMBERS) == 4 and len(memo.ARCHIVES) == 3
    assert [(k, i, dest) for k, r in memo.RETAINED.items() for i, dest in r.calls] == [
        ("memoForward", 5, "memoStart"), ("memoStart", 12, "onceGet"), ("onceGet", 6, "atomicStart")
    ]
    proc = subprocess.run([sys.executable, "-B", memo.__file__, "--check"],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.strip() == SUCCESS


@pytest.mark.parametrize(("old", "new"), [
    ("0x91076000", "0x91074000"),  # transaction memo offset
    ("0x37000048", "0x36000048"),  # reverse hit and miss
    ("0x3c811120", "0x3c801120"),  # overwrite the low half of the return value
    ("0x52801fe8", "0x52800008"),  # result tag
    ("0x37000808", "0x370007e8"),  # change epilogue target
    ("0x17fffffb", "0x17fffffa"),  # return via the wrong branch
    ("0x91008000", "0x91007000"),  # Once state offset
    ("0x52800041", "0x52800001"),  # relaxed load order
    ("0xb4000080", "0xb5000080"),  # reverse the completed-state test
    ("0x54000240", "0x54000260"),  # skip the pointer reload
    ("0xf8bfc108", "0xf9400108"),  # replace LDAPR with a plain LDR
    ("0xf85f83a0", "0xf85f83a1"),  # wrong return register
    ("0x25e4a0", "0x25e4a4"),      # move the shared epilogue
])
def test_lean_drift(memo, old, new):
    source = memo.LEAN.read_text(encoding="utf-8")
    assert old in source
    with pytest.raises(ValueError, match="Lean"):
        memo.check(source.replace(old, new, 1), memo.RETAINED)


@pytest.mark.parametrize("key", ["memoForward", "memoStart", "onceGet"])
def test_bad_site(memo, key):
    source = memo.LEAN.read_text(encoding="utf-8")
    r = memo.RETAINED[key]
    i, dest = r.calls[0]
    for calls in ((), ((i, key),), ((i + 1, dest),)):
        with pytest.raises(ValueError, match="BR26 relocations"):
            memo.check(source, {**memo.RETAINED, key: replace(r, calls=calls)})


def test_missing_or_moved_window(memo):
    source = memo.LEAN.read_text(encoding="utf-8")
    r = memo.RETAINED["atomicRead"]
    for altered in (replace(r, pc=r.pc + 4), replace(r, owner="memoStart"), replace(r, words=r.words[:-1])):
        with pytest.raises(ValueError):
            memo.check(source, {**memo.RETAINED, "atomicRead": altered})
    with pytest.raises(ValueError, match="window set"):
        memo.check(source, {"atomicRead": r})


def test_once_get_import(memo, monkeypatch):
    pc, size, name = memo.SYMBOLS["onceGet"]
    strings = (name + "\0" + memo.SYMBOLS["atomicStart"][2] + "\0").encode()
    symbol = struct.pack("<IBBHQ", 0, 15, 1, 0, pc)
    target = struct.pack("<IBBHQ", len(name)+1, 1, 0, 0, 0)
    reloc = struct.pack("<II", pc + 24, 0x2D000001)
    with mmap.mmap(-1, pc + size) as code:
        struct.pack_into("<18I", code, pc, *memo.RETAINED["onceGet"].words)

        def read(relocs=reloc, symbols=symbol+target, data=strings):
            monkeypatch.setattr(memo, "tables", lambda raw: (code, relocs, symbols, 0, len(raw)))
            return memo.extract(data, "onceGet")

        assert read() == {"onceGet": memo.RETAINED["onceGet"]}
        for wrong in (reloc + reloc, struct.pack("<II", pc + 24, 0x3D000001), struct.pack("<II", pc + 25, 0x2D000001)):
            with pytest.raises(ValueError, match="unexpected memo relocation"):
                read(wrong)
        with pytest.raises(ValueError, match="symbol index"):
            read(symbols=symbol)
        with pytest.raises(ValueError, match="memo import"):
            read(data=strings.replace(b"k256", b"k257"))
        with pytest.raises(ValueError, match="memo import"):
            read(symbols=symbol + struct.pack("<IBBHQ", len(name)+1, 15, 1, 0, pc))
        with pytest.raises(ValueError, match="extent"):
            read(symbols=symbol + target + struct.pack("<IBBHQ", 0, 15, 1, 0, pc+4))


def test_wrong_archive(memo, tmp_path):
    path = tmp_path / "wrong.rlib"
    path.write_bytes(b"wrong archive")
    with pytest.raises(ValueError, match="SHA-256 differs"):
        memo.archive(path, tmp_path)


@pytest.mark.parametrize("flag", ["--rlib", "--deps"])
def test_requires_both_inputs(memo, flag, tmp_path):
    proc = subprocess.run([sys.executable, "-B", memo.__file__, "--check", flag, str(tmp_path)],
                          text=True, capture_output=True)
    assert proc.returncode == 2 and "requires both --rlib FILE and --deps DIR" in proc.stderr


def test_original_archives(memo):
    core = os.environ.get("FASTPQ_DISPATCH_RLIB")
    deps = os.environ.get("FASTPQ_DISPATCH_PROVIDER_DEPS")
    if not core or not deps:
        pytest.skip("set FASTPQ_DISPATCH_RLIB and FASTPQ_DISPATCH_PROVIDER_DEPS for archive replay")
    proc = subprocess.run([sys.executable, "-B", memo.__file__, "--check", "--rlib", core, "--deps", deps],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.splitlines()[-1] == SUCCESS
    for name, sha in memo.ARCHIVES.items():
        assert f"{name} archive SHA-256 {sha}" in proc.stdout
    for name, (_, sha, _) in memo.MEMBERS.items():
        assert f"{name} member SHA-256 {sha}" in proc.stdout
