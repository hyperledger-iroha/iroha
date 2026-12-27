"""Test signed arm64 branches, the helper call graph and the linked FASTPQ capture."""

from dataclasses import replace
import importlib
import os
from pathlib import Path
import struct
import sys

import pytest


@pytest.fixture
def linker(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_link")


@pytest.mark.parametrize("offset", [-33554432, -1, 0, 1, 33554431])
def test_branch_uses_current_pc_and_signed_words(linker, offset):
    base = 1 << 28
    code = struct.pack("<II", 0xD503201F, 0x94000000 | (offset & 0x3FFFFFF))
    image = linker.Linked(base, code, {"entry": base}, {"stub": base + 4 + 4 * offset})
    rows = [("owner", "entry", [0xD503201F, 0x94000000], [(1, "copy", "stub")])]
    assert list(linker.resolve(image, rows))[0][3] == [(1, "copy", "stub", image.stubs["stub"], True)]
    with pytest.raises(ValueError, match="branch destination"):
        list(linker.resolve(replace(image, stubs={"stub": image.stubs["stub"] + 4}), rows))
    for stubs in ({}, {"entry": base}):
        with pytest.raises(ValueError, match="missing target"):
            replace(image, stubs=stubs).target("entry" if stubs else "stub")


def test_only_complete_bundle_regions_are_read(linker):
    for args in ((-1, 1), (0, -1), (3, 2)):
        with pytest.raises(ValueError, match="truncated"):
            linker.region(b"abcd", *args)
    assert linker.region(b"abcd", 2, 2) == b"cd"
    header = struct.pack("<8I", 0xFEEDFACF, 0x100000C, 0, 8, 1, 8, 0, 0)
    for data in (b"", bytes(32), header, header + bytes(8), header + struct.pack("<II", 2, 8)):
        with pytest.raises(ValueError):
            linker.linked(data)


def test_call_slots_and_symbols_are_mandatory(linker):
    image = linker.Linked(4, struct.pack("<I", 0x94000000), {"entry": 4}, {})
    call = (0, "copy", "entry")
    for calls in ([], [call, call], [(-1, "copy", "entry")], [(1, "copy", "entry")]):
        with pytest.raises(ValueError):
            list(linker.resolve(image, [("owner", "entry", [0x94000000], calls)]))
    for name, word in (("entry", 0xD503201F), ("other", 0x94000000)):
        with pytest.raises(ValueError):
            list(linker.resolve(image, [("owner", name, [word], [call])]))


@pytest.fixture
def compiled(linker):
    path = os.environ.get("FASTPQ_TEST_RLIB")
    if not path:
        pytest.skip("set FASTPQ_TEST_RLIB to the single-unit arm64 archive")
    return linker.native.object_bytes(Path(path).resolve())


def test_result_helpers_and_mismatched_callee(linker, compiled, monkeypatch, tmp_path):
    helpers = importlib.import_module("fastpq_codegen")
    rows = list(helpers.extract(compiled))
    assert (len(rows), sum(len(r[2]) for r in rows), sum(len(r[3]) for r in rows)) == (8, 143, 10)
    assert helpers.render(rows) == helpers.TARGET.read_text(encoding="utf-8")
    output = tmp_path / "CodegenImage.lean"
    monkeypatch.setattr(sys, "argv", ["codegen", os.environ["FASTPQ_TEST_RLIB"], "--emit", str(output)])
    helpers.main()
    assert output.read_bytes() == helpers.TARGET.read_bytes()
    code, symbols, labels = linker.native.text_section(compiled)
    _, name, _, sites = next(row for row in rows if row[0] == "mapWork")
    i = next(i for i, tag, _ in sites if tag == "work")
    labels[symbols[name] + 4 * i] = "wrong_target"
    monkeypatch.setattr(linker.native, "text_section", lambda _: (code, symbols, labels))
    with pytest.raises(ValueError, match="unexpected helper target"):
        list(helpers.extract(compiled))


def test_linked_capture_every_instruction(linker, compiled, monkeypatch, tmp_path):
    bundle = os.environ.get("FASTPQ_TEST_BUNDLE")
    if not bundle and sys.platform == "darwin":
        bundle = str(linker.link(compiled, tmp_path))
    if not bundle:
        pytest.skip("set FASTPQ_TEST_BUNDLE to the linked Mach-O bundle")
    helpers = importlib.import_module("fastpq_codegen")
    data = Path(bundle).read_bytes()
    image = linker.linked(data)
    assert linker.render(compiled, data) == linker.TARGET.read_text(encoding="utf-8")
    capture = tmp_path / "LinkImage.lean"
    monkeypatch.setattr(sys, "argv", ["link", os.environ["FASTPQ_TEST_RLIB"], "--bundle", bundle,
                                      "--emit", str(capture)])
    linker.main()
    assert capture.read_bytes() == linker.TARGET.read_bytes()
    rows = [*linker.native.extract(compiled), *helpers.extract(compiled)]
    assert (len(rows), sum(len(r[3]) for r in rows)) == (16, 37)
    buf = bytearray(image.text)
    changed = replace(image, text=buf)
    checked = set()
    for row in rows:
        offset = image.local[row[1]] - image.base
        for word in range(len(row[2])):
            pos = offset + 4 * word
            buf[pos] ^= 1
            with pytest.raises(ValueError, match="instruction change|branch destination"):
                list(linker.resolve(changed, [row]))
            buf[pos] ^= 1
            checked.add(pos)
    assert len(checked) == 460


def test_apple_linker_capture(linker, compiled, tmp_path):
    if sys.platform != "darwin":
        pytest.skip("Apple ld requires the Darwin SDK")
    data = linker.link(compiled, tmp_path).read_bytes()
    linker.check(compiled, data, None)
