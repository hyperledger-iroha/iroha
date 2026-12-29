"""Metered closure replay. Set FASTPQ_DISPATCH_RLIB for the original arm64 library."""

from dataclasses import replace
import importlib
import mmap
import os
from pathlib import Path
import struct
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def caller():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_caller")


@pytest.fixture(scope="module")
def sources(caller):
    paths = (caller.CALLER, caller.CAPTURE, caller.native.LEAN, caller.ORIGIN, caller.GUARD)
    return [p.read_text(encoding="utf-8") for p in paths]


def test_retained(caller, sources):
    patched = caller.check(*sources, caller.RETAINED)
    assert len(patched) == 30
    assert patched["caller", 7] == 0x941174D4
    assert patched["caller", 16] == 0x94998841
    assert patched["setup", 22] == 0x960A9049
    assert patched["lifeDirect", 10] == 0x955B9A5D
    assert patched["thunk", 15] == 0x942BD015
    assert patched["feeNew", 8] == 0x97D1B15F
    assert patched["feeNew", 11] == 0x9783738D
    assert ("feeNew", 23) not in patched
    assert not any(("feeOnce", i) in patched for i in (11, 15))
    assert ("lifeDirect", 6) not in patched  # memcpy is external.
    assert ("iterNext", 1) not in patched
    result = caller.RETAINED["lifeResult"]
    assert result.pc == caller.SYMBOLS["life"][0] + 151*4 and len(result.words) == 38
    assert result.calls == ((26, "memcpy"), (30, "memcpy"))
    assert not any(("lifeResult", i) in patched for i, _ in result.calls)
    resume = caller.RETAINED["lifeResume"]
    assert resume.pc == caller.SYMBOLS["life"][0] + 244*4
    assert resume.words == (0x17ffffc5,) and not resume.calls
    cli = subprocess.run([sys.executable, "-B", caller.__file__, "--check"],
                         check=True, text=True, capture_output=True)
    assert "731 arm64 words in 64 Lean regions" in cli.stdout
    assert "44 BR26 sites (30 local, 14 external)" in cli.stdout


def test_guard_windows(caller):
    windows = caller.GUARD_REGIONS
    assert len(windows) == 13 and sum(len(r.words) for r in windows.values()) == 115
    for key in ("enable", "journalSome", "active", "instructions", "payloadBody", "ptrSome", "ptrEq"):
        r = windows[key]
        assert r.owner == key and (r.pc, 4*len(r.words)) == caller.SYMBOLS[key][:2]
        assert r.words[-1] == 0xd65f03c0
    for key, first, last in (
        ("enableLoad", 14, 24), ("enableCall", 31, 33), ("activeCall", 48, 49),
        ("bodyLoad", 52, 77), ("slotCheck", 86, 91), ("indexCheck", 156, 158),
    ):
        r = windows[key]
        assert r.owner == "origin" and r.pc == caller.SYMBOLS["origin"][0] + first*4
        assert len(r.words) == last - first + 1
    assert caller.local_calls(windows) == {
        ("enableCall", 2): 0x9437534D,
        ("activeCall", 1): 0x942445FE,
        ("bodyLoad", 1): 0x94865E3F,
        ("slotCheck", 2): 0x94865F4E,
        ("slotCheck", 5): 0x966FE185,
        ("enable", 4): 0x97BDF8A1,
        ("instructions", 2): 0x97EB59A5,
        ("ptrSome", 12): 0x956ABC66,
    }
    imports = {(key, i): dest for key, r in windows.items() for i, dest in r.calls if dest in caller.EXTERNAL}
    assert imports == {
        ("bodyLoad", 21): "constDeref", ("bodyLoad", 23): "sliceGet",
        ("enable", 9): "sealSome", ("indexCheck", 2): "indexNone",
    }


def test_origin_windows(caller):
    windows = caller.ORIGIN_REGIONS
    assert len(windows) == 31 and sum(len(r.words) for r in windows.values()) == 335
    for key in ("tryIndex", "mapOr", "makeDirect", "getter", "asRef", "mapOrigin", "originField", "setter"):
        r = windows[key]
        assert r.owner == key and (r.pc, 4*len(r.words)) == caller.SYMBOLS[key][:2]
        assert r.words[-1] == 0xd65f03c0
    assert windows["originSelect"].pc == caller.SYMBOLS["origin"][0] + 159*4
    assert windows["lifeRestore"].pc == caller.SYMBOLS["life"][0] + 129*4
    assert windows["policyFields"].pc == windows["policyEntry"].pc + 17*4
    assert caller.local_calls(windows) == {
        ("originEntry", 13): 0x940000A9,
        ("originSelect", 3): 0x94B52E1F,
        ("originSelect", 17): 0x9683075C,
        ("mapOr", 23): 0x9557962C,
        ("derivedRead", 3): 0x94375254,
        ("getter", 4): 0x97BDF8D9,
        ("getter", 6): 0x963B1B74,
        ("mapOrigin", 12): 0x956D40D0,
        ("lifeRead", 3): 0x95ADD3AD,
        ("lifeInstall", 8): 0x95ADD467,
        ("lifeRestore", 7): 0x95ADD434,
    }


def test_fee_input_windows(caller):
    fee = caller.RETAINED["meterFee"]
    assert fee.owner == "meter" and fee.pc == caller.SYMBOLS["meter"][0] + 46*4
    assert len(fee.words) == 7 and not fee.calls
    for key in ("feeNew", "feeTransaction", "feeCell", "feeOnce"):
        r = caller.RETAINED[key]
        assert r.owner == key and (r.pc, 4*len(r.words)) == caller.SYMBOLS[key][:2]
        assert r.words[-1] == 0xd65f03c0
    assert caller.RETAINED["feeNew"].calls == ((8, "feeCell"), (11, "feeOnce"), (23, "memcpy"))
    assert caller.RETAINED["feeOnce"].calls == ((11, "memcpy"), (15, "memcpy"))


@pytest.mark.parametrize(("index", "old", "new"), [
    (0, "callerPC+28 then relocate w pc custodyPC", "callerPC+32 then relocate w pc custodyPC"),
    (0, "callerPC+64 then relocate w pc entryPC", "callerPC+64 then relocate w pc custodyPC"),
    (0, "0x37000140", "0x36000140"),  # invert the attachment test
    (0, "0xf9400922", "0xf9400d22"),  # swap the authority and instruction loads
    (0, "0x6495584", "0x649552c"),
    (0, "0x1a9f17e0", "0x1a9f07e0"),
    (1, "0xf90177e2", "0xf90177e1"),  # spilled authority
    (1, "0xf9018fe3", "0xf9018fe2"),  # spill fee input
    (1, "0xf9418fe3", "0xf9418be3"),  # reload fee input
    (1, "0xb9032fe9", "0xb90333e9"),  # overlap the transaction pointer
    (1, "0xf9400069", "0xf9400469"),  # load input.transaction
    (1, "0xf9019be9", "0xf9019fe9"),  # overwrite the custody slot
    (1, "0x84313bc", "0x84313c0"),  # accessor address
    (1, "0xf9400000", "0xf9400400"),  # accessor reads the second field
    (1, "0xf9000100", "0xf9000500"),  # constructor stores at +8
    (1, "0x3c808100", "0x3c800100"),  # bytes cache overlaps transaction
    (1, "0xf9000928", "0xf9000d28"),  # Cell final word
    (1, "0xf81d03bf", "0xf81d83bf"),  # OnceCell tag
    (1, "0xf900efe2", "0xf900efe3"),  # iterator item
    (1, "0x66f1a58", "0x66f1a5c"),  # selector called by the meter
    (1, "0xf90ce7ea", "0xf90ce7eb"),  # captured authority
    (1, "0x7103fd08", "0x7103f908"),  # previous origin
    (1, "0x52800508", "0x52800408"),  # closure copy width
    (1, "0x140000b3", "0x140000b4"),  # direct continuation
    (1, "0x951b74", "0x951b78"),  # trampoline PC
    (1, "0x17ffffc5", "0x17ffffc6"),  # skip the first epilogue instruction
    (1, "0xb1000929", "0xb1000529"),  # panic tag comparison
    (1, "0x52800f08", "0x52800608"),  # result copy width
    (1, "0xa8c26ffc", "0xa8c16ffc"),  # restore the original SP
    (1, "0xf9401521", "0xf9401121"),  # state loaded by the thunk
    (2, "0x869a35c", "0x869a360"),  # target in FastpqDispatchNative
    (3, "0x66f1a58", "0x66f1a5c"),  # selector entry
    (3, "0x3707fde0", "0x3607fde0"),  # invert the entry hash guard
    (3, "0x540000c8", "0x540000c2"),  # reject index u32::MAX
    (3, "0x14000009", "0x14000008"),  # skip makeDirect
    (3, "0x3900011f", "0x3900051f"),  # direct tag position
    (3, "0xb900052a", "0xb900092a"),  # derived field offsets
    (3, "0xf940a808", "0xf940ac08"),  # getter reads a different field
    (3, "0xb9015928", "0xb9015528"),  # setter overwrites the wrong final word
    (3, "0xf9404be8", "0xf9404fe8"),  # restore from the wrong saved slot
    (3, "0xb9001fe3", "0xb9001fe2"),  # spill callback index in place of policy
    (3, "0x381f53a9", "0x381f43a9"),  # policy overlaps the tag
    (4, "0x88898f0", "0x88898f4"),  # entrypoint hash call
    (4, "0xf950b408", "0xf950b808"),  # world pointer offset
    (4, "0x91096500", "0x91096100"),  # seal byte offset
    (4, "0x5284c788", "0x5284c7a8"),  # callback depth offset
    (4, "0x78686808", "0x38686808"),  # byte instead of halfword
    (4, "0x91028000", "0x9102a000"),  # executable field offset
    (4, "0xb4000108", "0xb5000108"),  # invert instruction variant
    (4, "0xf94027e2", "0xf94023e2"),  # item index
    (4, "0x910217e8", "0x910213e8"),  # digest buffer
    (4, "0x91050100", "0x91052100"),  # entrypoint index option
    (4, "0xeb000028", "0xeb010028"),  # pointer compared to itself
])
def test_lean_drift(caller, sources, index, old, new):
    altered = list(sources)
    assert old in altered[index]
    altered[index] = altered[index].replace(old, new, 1)
    with pytest.raises(ValueError, match="Lean"):
        caller.check(*altered, caller.RETAINED)


@pytest.mark.parametrize(("name", "site", "target"), [
    ("caller", 7, "deref"),
    ("caller", 16, "attached"),
    ("caller", 29, "custody"),
    ("caller", 37, "entry"),
    ("setup", 22, "caller"),
    ("feeNew", 8, "feeOnce"),
    ("feeNew", 11, "feeCell"),
    ("feeNew", 23, "feeTransaction"),
    ("feeOnce", 11, "feeNew"),
    ("feeOnce", 15, "feeCell"),
    ("iterNext", 1, "memcpy"),
    ("lifeDirect", 6, "next"),
    ("lifeDirect", 10, "thunk"),
    ("lifeCatch", 17, "caller"),
    ("lifeResult", 26, "catch"),
    ("lifeResult", 30, "next"),
    ("thunk", 10, "next"),
    ("thunk", 15, "entry"),
    ("originEntry", 13, "origin"),
    ("originSelect", 3, "mapOr"),
    ("originSelect", 17, "tryIndex"),
    ("mapOr", 23, "derived"),
    ("derivedRead", 3, "setter"),
    ("getter", 4, "mapOrigin"),
    ("getter", 6, "asRef"),
    ("mapOrigin", 12, "makeDirect"),
    ("lifeRead", 3, "setter"),
    ("lifeInstall", 8, "getter"),
    ("lifeRestore", 7, "getter"),
    ("enableCall", 2, "active"),
    ("activeCall", 1, "enable"),
    ("bodyLoad", 1, "payloadBody"),
    ("bodyLoad", 21, "sliceGet"),
    ("bodyLoad", 23, "constDeref"),
    ("slotCheck", 2, "ptrSome"),
    ("slotCheck", 5, "ptrEq"),
    ("indexCheck", 2, "sealSome"),
    ("enable", 4, "sealSome"),
    ("enable", 9, "journalSome"),
    ("instructions", 2, "entryHash"),
    ("ptrSome", 12, "active"),
])
def test_branch_destination(caller, sources, name, site, target):
    r = caller.RETAINED[name]
    calls = tuple((i, target if i == site else callee) for i, callee in r.calls)
    assert calls != r.calls
    with pytest.raises(ValueError, match="BR26 relocations"):
        caller.check(*sources, {**caller.RETAINED, name: replace(r, calls=calls)})


def test_origin_branch_addend(caller):
    region = caller.RETAINED["originEntry"]
    changed = replace(region, words=region.words[:-1] + (0x94000001,))
    with pytest.raises(ValueError, match="BR26 addend"):
        caller.local_calls({"originEntry": changed})


@pytest.mark.parametrize(("key", "slot", "changed"), [
    ("lifeDirect", 11, 0x140000b2),
    ("lifeResume", 0, 0x17ffffc6),
    ("lifeResume", 0, 0x97ffffc5),  # BL would clobber LR
])
def test_return_branches(caller, key, slot, changed):
    region = caller.RETAINED[key]
    words = list(region.words)
    words[slot] = changed
    with pytest.raises(ValueError, match="lifecycle B"):
        caller.direct_resume({**caller.RETAINED, key: replace(region, words=tuple(words))})


def test_extract_exact_symbol_slots(caller):
    # An anonymous mapping lets us address the sampled words at their absolute
    # text offsets without reading or storing an entire compiler object.
    symbols, calls = {}, {}
    names = {key: name for key, (_, _, name) in caller.SYMBOLS.items()} | caller.EXTERNAL
    for pc, nbytes, name in caller.SYMBOLS.values():
        symbols[name] = pc
        symbols[name + ".end"] = pc + nbytes
    with mmap.mmap(-1, max(symbols.values())) as code:
        for region in caller.RETAINED.values():
            struct.pack_into(f"<{len(region.words)}I", code, region.pc, *region.words)
            for i, target in region.calls:
                calls[region.pc + i * 4] = names[target]
        assert caller.extract(code, symbols, calls) == caller.RETAINED
        pc = caller.RETAINED["caller"].pc
        with pytest.raises(ValueError, match="extent"):
            caller.extract(code, {**symbols, "__Rextra": pc + 4}, calls)
        with pytest.raises(ValueError, match="unexpected caller BR26"):
            caller.extract(code, symbols, {**calls, pc + 64: "entry"})
        with pytest.raises(ValueError, match="symbol"):
            caller.extract(code, {}, calls)
        altered = caller.extract(code, symbols, {k: v for k, v in calls.items() if k != pc + 28})
        with pytest.raises(ValueError, match="missing or extra"):
            caller.local_calls(altered)


def test_archive_digest(caller, tmp_path):
    path = tmp_path / "wrong.rlib"
    path.write_bytes(b"not the pinned archive")
    with pytest.raises(ValueError, match="archive SHA-256"):
        caller.archive(path)


def test_original_archive(caller):
    path = os.environ.get("FASTPQ_DISPATCH_RLIB")
    if not path:
        pytest.skip("set FASTPQ_DISPATCH_RLIB to the pinned arm64 Core library")
    result = subprocess.run([sys.executable, "-B", caller.__file__, "--rlib", path],
                            capture_output=True, text=True, check=True)
    assert caller.native.ARCHIVE_SHA in result.stdout and caller.native.OBJECT_SHA in result.stdout
    assert "0x941174d4 and 0x94998841" in result.stdout
    assert "0x97d1b15f and 0x9783738d" in result.stdout
