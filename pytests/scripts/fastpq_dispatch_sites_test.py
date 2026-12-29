"""Bind all arm64 linker windows to the archive checker inputs."""

from dataclasses import replace
import importlib
from pathlib import Path
import subprocess
import sys

import pytest


@pytest.fixture(scope="module")
def sites():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_sites")


def test_census_and_cli(sites, tmp_path):
    rows = sites.expected()
    windows = [row for row in rows if row.startswith("window ")]
    calls = [row for row in rows if row.startswith("call ")]
    assert len(windows) == 85 and sum(len(row.split()) - 3 for row in windows) == 1069
    assert len(calls) == 69 and len({tuple(row.split()[1:3]) for row in calls}) == 69
    assert sum(" memcpy " in row for row in calls) == 20
    unwind = {"catchUnwind", "rustTry", "doCall", "doCatch", "shim"}
    prior = [row for row in windows if row.split()[1] not in unwind]
    original = [row for row in calls if row.split()[1] not in unwind]
    assert len(prior) == 80 and sum(len(row.split()) - 3 for row in prior) == 914
    assert len(original) == 53 and sum(" memcpy " in row for row in original) == 9
    assert not any(row.startswith("call rustTry ") for row in calls)  # both are indirect BLR
    path = tmp_path / "dispatch-sites.txt"
    path.write_text("\n".join(reversed(rows)) + "\n", encoding="utf-8")
    out = subprocess.run([sys.executable, "-B", sites.__file__, "--lean", path],
                         text=True, capture_output=True, check=True)
    assert "85 windows, 1069 arm64 words" in out.stdout
    assert "all 69 owner-relative BL sites, including 20 memcpy calls" in out.stdout


@pytest.mark.parametrize(("old", "bad"), [
    ("call meter 1536 enumerateNext", "call meter 1536 sliceNext"),
    (f"window meter {0x86ac5a0} ", f"window meter {0x86ac5a4} "),
    ("window feeTransaction ", "window feeNew "),
    ("call feeNew 32 feeCell", "call feeNew 32 feeOnce"),
    ("call feeNew 44 feeOnce", "call feeNew 44 feeCell"),
    ("call feeNew 92 memcpy", "call feeNew 92 feeTransaction"),
    ("call feeOnce 44 memcpy", "call feeCell 44 memcpy"),
    ("call feeOnce 60 memcpy", "call feeOnce 64 memcpy"),
    ("call direct 20 profile", "call direct 16 profile"),
    ("call profile 32 policy", "call direct 32 policy"),
    ("call life 416 memcpy", "call life 416 caller"),
    ("call thunk 40 memcpy", "call thunk 40 catchUnwind"),
    ("call enumerateNext 164 panicOverflow", "call enumerateNext 164 sliceNext"),
    ("call caller 64 direct 2483027968", "call caller 64 direct 2483027969"),
    ("window custody ", "window caller "),
    ("call life 428 catchUnwind", "call life 428 doCall"),
    ("call life 708 memcpy", "call life 708 catchUnwind"),
    ("call life 724 memcpy", "call life 720 memcpy"),
    (f"window life {0x951b74} {0x17ffffc5}", f"window life {0x951b74} {0x17ffffc6}"),
    ("call catchUnwind 108 rustTry", "call catchUnwind 108 doCatch"),
    ("window rustTry ", "window catchUnwind "),
    ("call doCall 56 shim", "call doCall 56 thunk"),
    ("call doCatch 20 cleanup", "call doCatch 20 cannotUnwind"),
    ("call doCatch 36 cannotUnwind", "call doCatch 36 cleanup"),
    ("call shim 48 thunk", "call shim 48 caller"),
    ("call origin 52 derived", "call origin 52 makeDirect"),
    ("call origin 648 tryIndex", "call origin 12 tryIndex"),
    ("call origin 704 mapOr", "call origin 704 makeDirect"),
    ("call mapOr 92 makeDirect", "call mapOr 92 derived"),
    ("call derived 92 getter", "call derived 92 setter"),
    ("call getter 16 asRef", "call getter 16 mapOrigin"),
    ("call getter 24 mapOrigin", "call getter 24 asRef"),
    ("call mapOrigin 48 originField", "call mapOrigin 48 getter"),
    ("call life 132 getter", "call life 132 setter"),
    ("call life 340 setter", "call life 544 setter"),
    ("call life 544 setter", "call life 540 setter"),
    (f"window withPolicy {0x953710} ", f"window withPolicy {0x953714} "),
    ("call origin 132 enable", "call origin 132 journalSome"),
    ("call origin 196 active", "call origin 196 enable"),
    ("call origin 212 instructions", "call origin 212 payloadBody"),
    ("call origin 292 constDeref", "call origin 292 sliceGet"),
    ("call origin 300 sliceGet", "call origin 300 sliceIndex"),
    ("call origin 352 entryHash", "call origin 352 ptrSome"),
    ("call origin 364 ptrSome", "call origin 364 ptrEq"),
    ("call origin 632 indexNone", "call origin 632 sealSome"),
    ("call enable 16 journalSome", "call enable 16 sealSome"),
    ("call enable 36 sealSome", "call enable 36 journalSome"),
    ("call instructions 8 payloadBody", "call instructions 8 entryHash"),
    ("call ptrSome 48 ptrEq", "call ptrSome 52 ptrEq"),
    ("call sliceGet 36 sliceIndex", "call sliceGet 36 constDeref"),
])
def test_changed_record_fails(sites, old, bad):
    text = "\n".join(sites.expected())
    assert text.count(old) == 1
    with pytest.raises(ValueError, match="linker inputs differ"):
        sites.check(text.replace(old, bad))


def test_missing_or_duplicated_record_fails(sites):
    rows = sites.expected()
    for changed in (rows[:-1], rows + [rows[-1]], rows[1:] + [rows[-1]]):
        with pytest.raises(ValueError, match="linker inputs differ"):
            sites.check("\n".join(changed))


def test_callback_pairs_are_distinct_from_bl_sites(sites, monkeypatch):
    retained = sites.unwind.RETAINED
    entry = retained["catching"]
    monkeypatch.setitem(retained, "catching", replace(entry, pages=entry.pages[:-1]))
    with pytest.raises(ValueError, match="callback address relocations"):
        sites.expected()


def test_guard_provider_names_are_bound_to_core_imports(sites, monkeypatch):
    symbols = sites.provider.SYMBOLS
    pc, size, _ = symbols["sliceGet"]
    monkeypatch.setitem(symbols, "sliceGet", (pc, size, symbols["sliceIndex"][2]))
    with pytest.raises(ValueError, match="wrong provider symbol for sliceGet"):
        sites.expected()


def test_guard_provider_coverage(sites, monkeypatch):
    rows = sites.provider.RETAINED
    item = rows["sliceIndex"]
    monkeypatch.setitem(rows, "sliceIndex", replace(item, words=item.words[:-1]))
    with pytest.raises(ValueError, match="incomplete guard provider sliceIndex"):
        sites.expected()
    monkeypatch.delitem(rows, "sliceIndex")
    with pytest.raises(ValueError, match="wrong guard provider set"):
        sites.expected()
