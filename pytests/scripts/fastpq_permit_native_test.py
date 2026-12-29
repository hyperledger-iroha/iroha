"""Check the Core permit Mach-O parser, arm64 patches and captured evidence."""

import importlib
from pathlib import Path
import struct
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def native(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_permit_native")


@pytest.fixture
def data(native):
    return native.capture(native.LINK.read_text(), native.LOAD.read_text())


def test_retained(native, data):
    native.check(data)
    assert sum(map(len, data.linked.values())) == 53
    assert sum(map(len, data.records.values())) == 8
    assert len(data.islands) == 12
    assert struct.unpack_from("<QQQQII", data.command, 24) == (
        2**32, 51663*16384, 0, 51663*16384, 5, 5
    )
    assert data.linked["destroy"] == data.original["destroy"]


@pytest.mark.parametrize(
    ("before", "after"),
    [
        ("0x8b2b4", "0x8b2b8"),
        ("0x102b50604", "0x102b50608"),
        ("0x94000000", "0x14000000"),
        ("0x95c61aab", "0x95c61aaa"),
        ("0x2d001f82", "0x2d001f83"),
        ("0x3d00053a", "0x3d00053b"),
        ("0x4c00053a", "0x4d00053a"),
        ("0x1328bf950", "0x1328bf958"),
        ("0x15f182a8", "0x15f182a9"),
        ("0x15f7a5ba", "0x95f7a5ba"),
        ("0x8b338", "0x8b340"),
        ("0x8b338", "0x8b339"),
        ("0x40d8e8", "0x40d8dc"),
        ("0x7b0024", "0x7b0020"),
        ("| .destroy =>", "| .apply =>"),
    ],
)
def test_changed_capture(native, before, after):
    src = native.LINK.read_text()
    assert before in src
    with pytest.raises(ValueError):
        native.check(native.capture(src.replace(before, after, 1), native.LOAD.read_text()))


def test_repeated_table_or_protection_drift(native):
    link = native.LINK.read_text()
    load = native.LOAD.read_text()
    with pytest.raises(ValueError, match="single source"):
        native.capture(link + link[link.index("def source"):link.index("def entry")], load)
    with pytest.raises(ValueError, match="sparse capture"):
        native.check(native.capture(link, load.replace("5,0,0,0,5,", "5,0,0,0,7,")))


def test_independent_pin(native):
    # Changing the original and the linked word together passes the local
    # branch arithmetic. The independent sparse digest must still reject it.
    link = native.LINK.read_text().replace("0x370000e8", "0x370000c8")
    with pytest.raises(ValueError, match="sparse capture"):
        native.check(native.capture(link, native.LOAD.read_text()))


def tiny_image():
    """A small arm64 image with a direct definition and one import."""
    result = bytearray(504)
    struct.pack_into("<8I", result, 0, 0xFEEDFACF, 0x100000C, 0, 2, 3, 336, 0, 0)
    struct.pack_into("<II16sQQQQIIII", result, 32, 25, 232, b"__TEXT", 4096, 16, 368, 16, 5, 5, 2, 0)
    struct.pack_into("<16s16sQQIIIIIII", result, 104,
                     b"__text", b"__TEXT", 4096, 4, 368, 2, 384, 4, 0, 0, 0)
    struct.pack_into("<16s16sQQIIIIIII", result, 184,
                     b"__stubs", b"__TEXT", 4100, 12, 372, 2, 0, 0, 0, 0, 12)
    struct.pack_into("<6I", result, 264, 2, 24, 416, 2, 448, 24)
    struct.pack_into("<II", result, 288, 11, 80)
    struct.pack_into("<II", result, 288+56, 472, 1)
    struct.pack_into("<I", result, 368, 0x94000001)
    # Two overlap the range; the third ends at the low edge and the last
    # begins at the high edge. The comparator rejects any overlap it did not expect.
    struct.pack_into("<8I", result, 384, 1, 0x2D000001, 4, 0x2D000001, 0, 0x2D000001, 8, 0x2D000001)
    struct.pack_into("<IBBHQ", result, 416, 1, 30, 1, 0, 4096)
    struct.pack_into("<IBBHQ", result, 432, 6, 1, 0, 512, 0)
    result[448:459] = b"\0main\0stub\0"
    struct.pack_into("<I", result, 472, 1)
    return result


def test_macho(native):
    m = native.Mach(bytes(tiny_image()), 2)
    assert m.text(4096, 1) == [0x94000001]
    assert m.relocations(4100, 1) == [(4097, 0x2D000001), (4100, 0x2D000001)]
    m.symbol(0, "main", 4096)
    m.symbol(1, "stub", 0, 0)
    m.stub(4100, 1)
    with pytest.raises(ValueError, match="indirect symbol"):
        m.stub(4100, 0)
    with pytest.raises(ValueError, match="wrong stub"):
        m.stub(4104, 1)
    with pytest.raises(ValueError, match="name"):
        m.symbol(0, "mai", 4096)
    with pytest.raises(ValueError, match="definition"):
        m.symbol(0, "main", 4100)
    with pytest.raises(ValueError, match="outside section"):
        m.text(4096, 2)
    with pytest.raises(ValueError, match="invalid symbol index"):
        m.symbol(2, "missing", 0)


@pytest.mark.parametrize(
    ("offset", "bad"),
    [(0, 0), (4, 1), (12, 1), (20, 4096), (36, 0), (96, 3), (268, 4), (272, 500), (292, 8)],
)
def test_bad_macho(native, offset, bad):
    original = tiny_image()
    struct.pack_into("<I", original, offset, bad)
    with pytest.raises(ValueError):
        native.Mach(bytes(original), 2)


def test_failed_live_comparison(native, data, tmp_path):
    with pytest.raises(ValueError, match="expected one"):
        native.verify(tmp_path, data)
    dst = tmp_path/"debug"/"incremental"/"iroha_core-test"/"objects"
    dst.mkdir(parents=True)
    (dst / next(iter(native.FILES))).write_bytes(tiny_image())
    with pytest.raises(ValueError, match="unreviewed"):
        native.verify(tmp_path, data)


def test_compare_uses_actual_object_and_linked_words(native, data):
    class File:
        def __init__(self, linked):
            self.image = linked

        def symbol(self, *args):
            pass

        def text(self, pc, n):
            table = data.entry if self.image else data.source
            role = next(name for name, addr in table.items() if addr == pc)
            assert n == len(data.original[role])
            return (data.linked if self.image else data.original)[role]

        def relocations(self, pc, _):
            role = next(name for name, addr in data.source.items() if addr == pc)
            return data.records[role]

    native.compare(File(False), 0, data)
    native.compare(File(False), 1, data)
    with pytest.raises(ValueError, match="mapping"):
        f = File(True)
        f.text_command = bytes(72)
        native.compare(f, 2, data)
    f = File(False)
    f.relocations = lambda *_: []
    with pytest.raises(ValueError, match="relocation table"):
        native.compare(f, 0, data)
    f = File(True)
    f.text = lambda *_: [0]
    with pytest.raises(ValueError, match="executable text"):
        native.compare(f, 2, data)


def test_command(native, tmp_path):
    cmd = [sys.executable, "-B", native.__file__, "--check"]
    ok = subprocess.run(cmd, check=True, capture_output=True, text=True)
    assert "retained capture only" in ok.stdout
    missing = subprocess.run(cmd + ["--target-dir", str(tmp_path)], capture_output=True, text=True)
    assert missing.returncode != 0 and "expected one" in missing.stderr
