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
    assert len(windows) == 98 and sum(len(row.split()) - 3 for row in windows) == 1265
    assert len(calls) == 83 and len({tuple(row.split()[1:3]) for row in calls}) == 83
    assert sum(" memcpy " in row for row in calls) == 20
    assert sorted(row.split()[1:3] for row in calls if " memcmp " in row) == [
        ["callBytes", "16"], ["entryBytes", "16"], ["txBytes", "16"],
    ]
    unwind = {"catchUnwind", "rustTry", "doCall", "doCatch", "shim"}
    prior = [row for row in windows if row.split()[1] not in unwind]
    original = [row for row in calls if row.split()[1] not in unwind]
    assert len(prior) == 93 and sum(len(row.split()) - 3 for row in prior) == 1110
    assert len(original) == 67 and sum(" memcpy " in row for row in original) == 9
    assert not any(row.startswith("call rustTry ") for row in calls)  # both are indirect BLR
    path = tmp_path / "dispatch-sites.txt"
    path.write_text("\n".join(reversed(rows)) + "\n", encoding="utf-8")
    out = subprocess.run([sys.executable, "-B", sites.__file__, "--lean", path],
                         text=True, capture_output=True, check=True)
    assert "98 windows, 1265 arm64 words" in out.stdout
    assert "all 83 owner-relative BL sites, including 20 memcpy and 3 memcmp calls" in out.stdout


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
    ("call origin 440 entryNe", "call origin 440 entryEq"),
    ("call origin 496 fromEntry", "call origin 44 fromEntry"),
    ("call origin 536 callNe", "call origin 536 txNe"),
    ("call origin 572 txHash", "call origin 572 entryHash"),
    ("call origin 612 txNe", "call origin 612 callNe"),
    ("call entryNe 8 entryEq", "call entryNe 8 callEq"),
    ("call callNe 8 callEq", "call callNe 8 txEq"),
    ("call txNe 8 txEq", "call txNe 8 entryEq"),
    ("call entryEq 108 entryBytes", "call entryEq 104 entryBytes"),
    ("call callEq 108 callBytes", "call callEq 108 entryBytes"),
    ("call txEq 108 txBytes", "call txEq 108 callBytes"),
    ("call entryBytes 16 memcmp", "call entryBytes 16 memcpy"),
    ("call callBytes 16 memcmp", "call callBytes 12 memcmp"),
    ("call txBytes 16 memcmp", "call entryBytes 16 memcmp"),
    ("window fromEntry ", "window entryBytes "),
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


@pytest.mark.parametrize("symbol", ["origin", "entryHash"])
def test_digest_setup_shares_caller_symbol(sites, monkeypatch, symbol):
    symbols = sites.digest.SYMBOLS
    pc, size, _ = symbols[symbol]
    monkeypatch.setitem(symbols, symbol, (pc, size, symbols["txHash"][2]))
    with pytest.raises(ValueError, match=f"wrong digest selector symbol {symbol}"):
        sites.expected()


@pytest.mark.parametrize("key", ["entryPrep", "callPrep", "txPrep"])
def test_digest_setup_abuts_selector_branches(sites, monkeypatch, key):
    rows = sites.digest.RETAINED
    monkeypatch.setitem(rows, key, replace(rows[key], pc=rows[key].pc + 4))
    with pytest.raises(ValueError, match="misplaced digest setup"):
        sites.expected()


def test_digest_helper_coverage(sites, monkeypatch):
    rows = sites.digest.RETAINED
    item = rows["callBytes"]
    monkeypatch.setitem(rows, "callBytes", replace(item, words=item.words[:-1]))
    with pytest.raises(ValueError, match="incomplete digest helper callBytes"):
        sites.expected()
    monkeypatch.delitem(rows, "callBytes")
    with pytest.raises(ValueError, match="wrong digest window set"):
        sites.expected()


def test_digest_import_is_memcmp(sites, monkeypatch):
    monkeypatch.setitem(sites.digest.EXTERNAL, "memcmp", "_memcpy")
    with pytest.raises(ValueError, match="wrong digest comparison import"):
        sites.expected()
