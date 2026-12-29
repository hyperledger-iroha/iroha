"""Core guard cross-object checks. Set FASTPQ_DISPATCH_PROVIDER_DEPS for archive replay."""

from dataclasses import replace
import hashlib
import importlib
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest

SUCCESS = "Matched 44 arm64 words in 5 provider routines, 4 Core imports and 1 provider BR26 site."


@pytest.fixture(scope="module")
def provider():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_provider")


@pytest.fixture(scope="module")
def sources(provider):
    return [p.read_text(encoding="utf-8") for p in (provider.LEAN, provider.caller.GUARD)]


def test_retained(provider, sources):
    provider.check(*sources, provider.RETAINED)
    assert len(provider.ARCHIVES) == 3 and len(provider.MEMBERS) == 4
    assert set(provider.ARCHIVES) == {archive for archive, _, _ in provider.MEMBERS.values()}
    assert sorted(k for _, _, keys in provider.MEMBERS.values() for k in keys) == sorted(provider.SYMBOLS)
    assert provider.RETAINED["sliceGet"].calls == ((9, "sliceIndex"),)
    for args in ([], ["--check"]):
        proc = subprocess.run([sys.executable, "-B", provider.__file__, *args],
                              text=True, capture_output=True, check=True)
        assert proc.stdout.strip() == SUCCESS


@pytest.mark.parametrize(("source", "old", "new"), [
    (0, "0x482638", "0x48263c"),  # constDeref starts one word later
    (0, "0xf9400501", "0xf9400101"),  # slice length aliases pointer
    (0, "0xaa0203e0", "0xaa0103e0"),  # pass length instead of index
    (0, "0x94000000", "0x94000001"),  # call addend
    (0, "0x54000083", "0x54000089"),  # accept the past-end index
    (0, "0x8b091108", "0x8b090d08"),  # halve the item stride
    (0, "0xf1000508", "0xf1000908"),  # entry index option discriminant
    (0, "0x71000908", "0x71000508"),  # seal option discriminant
    (1, "0xf94027e2", "0xf94027e1"),  # index register at the Core call
])
def test_lean_mutation(provider, sources, source, old, new):
    altered = list(sources)
    assert old in altered[source]
    altered[source] = altered[source].replace(old, new, 1)
    with pytest.raises(ValueError, match="Lean"):
        provider.check(*altered, provider.RETAINED)


@pytest.mark.parametrize("key", ["constDeref", "sliceGet", "sealSome", "indexNone"])
def test_wrong_core_symbol(provider, sources, monkeypatch, key):
    monkeypatch.setitem(provider.caller.EXTERNAL, key, provider.SYMBOLS["sliceIndex"][2])
    with pytest.raises(ValueError, match="Core import symbol"):
        provider.check(*sources, provider.RETAINED)


def test_core_slot_mutation(provider, sources, monkeypatch):
    record = provider.caller.GUARD_REGIONS["enable"]
    changed = replace(record, calls=((4, "journalSome"), (9, "indexNone")))
    for records in (provider.caller.GUARD_REGIONS, provider.caller.RETAINED):
        monkeypatch.setitem(records, "enable", changed)
    with pytest.raises(ValueError, match="Core guard relocation sites"):
        provider.check(*sources, provider.RETAINED)


def test_record_mutations(provider, sources):
    item = provider.RETAINED["sliceGet"]
    for changed in (
        replace(item, owner="sliceIndex"),
        replace(item, pc=item.pc + 4),
        replace(item, words=item.words[:-1]),
        replace(item, words=item.words[:-1] + (0,)),
        replace(item, calls=((9, "constDeref"),)),
        replace(item, calls=((8, "sliceIndex"),)),
    ):
        with pytest.raises(ValueError):
            provider.check(*sources, {**provider.RETAINED, "sliceGet": changed})
    with pytest.raises(ValueError, match="provider set"):
        provider.check(*sources, {"sliceGet": item})


def test_extract_member(provider):
    record = provider.RETAINED["sliceGet"]
    pc, size, symbol = provider.SYMBOLS["sliceGet"]
    target, _, name = provider.SYMBOLS["sliceIndex"]
    code = bytearray(pc + size)
    struct.pack_into(f"<{size // 4}I", code, pc, *record.words)
    symbols = {symbol: pc, name: target, "following": pc + size}
    calls = {pc + 36: name}
    assert provider.extract("sliceGet", code, symbols, calls) == record
    for altered, reason in (({symbol: pc + 4}, "symbol"), ({"following": pc + size - 4}, "extent"),
                            ({name: target + 4}, "destination")):
        with pytest.raises(ValueError, match=reason):
            provider.extract("sliceGet", code, {**symbols, **altered}, calls)
    for altered, reason in (({}, "missing BR26"), ({pc + 36: "other"}, "destination"),
                            ({pc + 32: name}, "instruction")):
        with pytest.raises(ValueError, match=reason):
            provider.extract("sliceGet", code, symbols, altered)
    struct.pack_into("<I", code, pc + 36, 0x94000001)
    with pytest.raises(ValueError, match="addend"):
        provider.extract("sliceGet", code, symbols, calls)


def test_archive_rejects_wrong_digest(provider, tmp_path):
    (tmp_path / next(iter(provider.ARCHIVES))).write_bytes(b"wrong archive")
    with pytest.raises(ValueError, match="archive SHA-256"):
        provider.archive(tmp_path)


@pytest.mark.parametrize("copies", [0, 1, 2])
def test_wrong_member(provider, tmp_path, monkeypatch, copies):
    member, (lib, _, _) = next(iter(provider.MEMBERS.items()))
    (tmp_path / lib).write_bytes(b"archive")
    monkeypatch.setattr(provider, "ARCHIVES", {lib: hashlib.sha256(b"archive").hexdigest()})

    def read_member(command, **kwargs):
        if command[1] == "-t":
            return (member + "\n") * copies
        assert command[1] == "-p" and command[-1] == member
        return b"wrong member"

    monkeypatch.setattr(provider.subprocess, "check_output", read_member)
    with pytest.raises(ValueError, match="member SHA-256" if copies == 1 else "expected one copy"):
        provider.archive(tmp_path)


def test_original_archives(provider):
    deps = os.environ.get("FASTPQ_DISPATCH_PROVIDER_DEPS")
    if not deps:
        pytest.skip("set FASTPQ_DISPATCH_PROVIDER_DEPS to the pinned dependencies directory")
    proc = subprocess.run([sys.executable, "-B", provider.__file__, "--check", "--deps", deps],
                          text=True, capture_output=True, check=True)
    assert proc.stdout.splitlines()[-1] == SUCCESS
    for name, sha in provider.ARCHIVES.items():
        assert f"{name} archive SHA-256 {sha}" in proc.stdout
    for name, (_, sha, _) in provider.MEMBERS.items():
        assert f"{name} member SHA-256 {sha}" in proc.stdout
