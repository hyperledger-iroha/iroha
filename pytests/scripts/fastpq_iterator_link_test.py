"""Check the iterator veneer capture. Set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE."""

import importlib
import os
from pathlib import Path
import sys

import pytest


@pytest.fixture(scope="module")
def link():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_iterator_link")


@pytest.fixture(scope="module")
def paths():
    rlib, bundle = os.getenv("FASTPQ_TEST_RLIB"), os.getenv("FASTPQ_TEST_BUNDLE")
    if not rlib or not bundle:
        pytest.skip("set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE")
    return Path(rlib).resolve(), Path(bundle).resolve()


@pytest.fixture(scope="module")
def files(link, paths):
    return link.object_bytes(paths[0]), paths[1].read_bytes()


def test_layout(link):
    assert link.IMPORTS == {"next": 0x3BD558, "deref": 0x3BD0C0}
    assert "Iterator4next" in link.caller.LABELS[link.IMPORTS["next"]]
    assert "Deref5deref" in link.caller.LABELS[link.IMPORTS["deref"]]
    assert link.INDICES == {"transfer": (247, 383), "effect": (393, 607)}


def test_uleb(link):
    assert link.uleb(bytes([8, 167, 14]), 1) == (1831, 3)
    assert link.uleb(bytes([255]*9+[1]), 0) == (2**64-1, 10)
    for raw in (b"", bytes([255]), bytes([255]*9+[2]), bytes([255]*11)):
        with pytest.raises(ValueError):
            link.uleb(raw, 0)


def test_reject_short_streams(link):
    for raw in (b"", b"\x40x", b"\x71\x80", b"\x51\x90", b"\0", b"\x73"):
        with pytest.raises(ValueError):
            link.eager(raw)
    record = b"\x72\x00\x3e\x40x\x00\x90\x00"
    for raw in (b"", record, record*2, record[:-1], record[1:]):
        with pytest.raises(ValueError):
            link.lazy(raw)


def test_cli(link, paths, monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["fastpq_iterator_link.py", "--check", *map(str, paths)])
    link.main()
    assert "four caller relocations, two lazy imports, 1240 rebase bytes" in capsys.readouterr().out


def test_references(link, files):
    before, after = files
    names = [link.caller.LABELS[x] for x in link.IMPORTS.values()]
    old, rows, strings = link.table(before, 7309040, 30125, 7791040, 5403592, names)
    new, other, linked = link.table(after, 7944632, 23105, 8329032, 5089216, names)
    assert [old[n] for n in names] == [29790, 29687]
    assert [new[n] for n in names] == [22769, 22666]
    assert sorted(strings.values()) == sorted(linked.values())
    assert all(row[4:] == b"\1" + bytes(11) for row in rows.values())
    assert all(row[4:] == b"\1\0\0\xfe" + bytes(8) for row in other.values())
    assert link.render(*files) in link.TARGET.read_text()


@pytest.mark.parametrize("pos", [
    6365448+4, 6365600+4, 6413296+4, 6413440+4,
    1504224, 1504768, 1660080, 1660936, 7355952+8, 7355984+8, 7784032+4,
])
def test_object_drift(link, files, pos):
    obj = bytearray(files[0])
    obj[pos] ^= 1
    with pytest.raises(ValueError, match="iterator"):
        link.check(obj, files[1], link.TARGET.read_text())


@pytest.mark.parametrize("pos", [
    184+72, 1360+12, 1474200, 1474744, 1630056, 1630912,
    0x3BD558, 0x3BD558+4, 0x3BD558+8, 0x3BD0C0, 0x3BD0C0+4, 0x3BD0C0+8,
    3924900, 3924900+20, 3942048, 3942048+4, 3942048+8, 3943224, 3943224+4, 3943224+8,
    5336216, 5337000, 5373952+1, 5373952+1221, 5373952+1239,
    5375192+31754, 5406952, 5576790+3, 5591311+5,
    7949320+8, 7959928+8, 8307288+7, 8308936+7, 8314296+6,
    8320020, 8320412, 8321632, 8327416, 8327808, 13046467,
])
def test_image_drift(link, files, pos):
    image = bytearray(files[1])
    image[pos] ^= 1
    with pytest.raises(ValueError):
        link.check(files[0], image, link.TARGET.read_text())


def test_eager_addresses(link, files):
    # An extra early DONE, a changed binder name, or a selector for segment two
    # must not impersonate a valid ordinary bind stream.
    code = files[1][5375192:5406952]
    link.eager(code)
    for pos in (0, code.index(b"dyld_stub_binder"), code.index(b"\x51\x71")+1):
        with pytest.raises(ValueError):
            link.eager(code[:pos] + bytes([0x72]) + code[pos+1:])


def test_lazy_alias(link, files):
    code = files[1][5406952:5639312]
    writes = link.lazy(code)
    assert len(writes) == 1830
    at, left = writes[8*1427]
    _, right = writes[8*1525]
    with pytest.raises(ValueError):
        link.lazy(code[:at] + right[:3] + left[3:] + code[at+len(left):])


@pytest.mark.parametrize("marker", ["def name :", "def owner :", "def oldIndex", "def newIndex",
                                    "def imageNames", "def rebaseBytes", "def imageRows"])
def test_lean_drift(link, files, marker, monkeypatch):
    source = link.TARGET.read_text()
    rows = link.render(*files)
    assert marker in rows
    monkeypatch.setattr(link, "render", lambda *_: rows)
    with pytest.raises(ValueError, match="stale iterator"):
        link.check(*files, source.replace(marker, "", 1))
