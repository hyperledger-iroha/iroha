"""Check the AArch64 image against a small Mach-O and, when supplied, rustc output."""

import importlib
import os
from pathlib import Path
import struct
import sys

import pytest


@pytest.fixture
def native(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_native")


BL, RET, NOP = 0x94000000, 0xD65F03C0, 0xD503201F
SYMBOL = "__RNv13fastpq_prover7backend11deep_engine26verification_payload_bytes"


def mach_o(words=(NOP, NOP, BL, RET, BL), callee="_memcpy", relocs=((8, 0x2D000001),)):
    """A __text symbol starting one word in, with an external branch relocation."""
    code = struct.pack(f"<{len(words)}I", *words)
    relocations = b"".join(struct.pack("<II", *r) for r in relocs)
    strings = f"\0{SYMBOL}\0{callee}\0".encode("ascii")
    symbols = struct.pack("<IBBHQ", 1, 0x0F, 1, 0, 4)
    symbols += struct.pack("<IBBHQ", len(SYMBOL) + 2, 1, 0, 0, 0)
    raw = 32 + 152 + 24
    rel = raw + len(code)
    sym = rel + len(relocations)
    header = struct.pack("<8I", 0xFEEDFACF, 0x100000C, 0, 1, 2, raw - 32, 0, 0)
    segment = struct.pack("<II56xII", 0x19, 152, 1, 0)
    section = struct.pack("<16s16sQQ4I16x", b"__text", b"__TEXT", 0, len(code), raw,
                          2, rel, len(relocs))
    symtab = struct.pack("<6I", 2, 24, sym, 2, sym + len(symbols), len(strings))
    return header + segment + section + symtab + code + relocations + symbols + strings


@pytest.fixture
def charge(native, monkeypatch):
    monkeypatch.setattr(native, "OWNERS", {"charge": native.OWNERS["charge"]})
    return native


def test_symbol_relative_call_and_first_return(charge):
    data = mach_o()
    code, symbols, calls = charge.text_section(data)
    assert struct.unpack("<5I", code) == (NOP, NOP, BL, RET, BL)
    assert symbols == {SYMBOL: 4}
    assert calls == {8: "_memcpy"}
    assert list(charge.extract(data)) == [
        ("charge", SYMBOL, [NOP, BL, RET], [(1, "copy", "_memcpy")])
    ]


@pytest.mark.parametrize(("offset", "value", "reason"), [
    (0, 0xFEEDFACE, "arm64"),
    (4, 0x1000007, "arm64"),
    (12, 2, "arm64"),
    (36, 180, "load command extent"),
    (104 + 32, 4, "text layout"),
    (184, 0, "missing code or symbols"),
])
def test_invalid_mach_o_layout(native, offset, value, reason):
    data = bytearray(mach_o())
    struct.pack_into("<I", data, offset, value)
    with pytest.raises(ValueError, match=reason):
        native.text_section(data)


@pytest.mark.parametrize(("changes", "reason"), [
    ({"relocs": ()}, "missing call relocation"),
    ({"relocs": ((9, 0x2D000001),)}, "BR26"),
    ({"relocs": ((8, 0x25000001),)}, "BR26"),
    ({"relocs": ((8, 0x2D000001),) * 2}, "BR26"),
    ({"words": (NOP, NOP, BL + 1, RET)}, "unexpected addend"),
    ({"words": (NOP, NOP, NOP, RET)}, "unexpected addend"),
    ({"words": (NOP, NOP, BL)}, "no RET"),
    ({"callee": "_other"}, "unreviewed call"),
    ({"callee": "_memcpy6as_ref"}, "unreviewed call"),
])
def test_reject_changed_calls_and_return(charge, changes, reason):
    with pytest.raises(ValueError, match=reason):
        list(charge.extract(mach_o(**changes)))


@pytest.mark.parametrize(("prefix", "label"), [
    ("__RNCdeep_engine16verify_committed", "body"),
    ("__RNdeep_engine16verify_committed", "committed"),
    ("__RNdeep_engine16verify_committed7map_err", "erase"),
    ("__RN20observe_verification", "observe"),
])
def test_relation_must_match_caller(native, prefix, label):
    owner = "entryAxt" if label == "committed" else "commitAxt"
    assert native.identify(prefix + "21AxtTransferSegmentAir", owner) == label
    with pytest.raises(ValueError, match="wrong monomorphization"):
        native.identify(prefix + "25ExecutionEffectSegmentAir", owner)


@pytest.mark.parametrize("members", ["lib.rmeta\n", "a.o\nb.o\n", "a.o\na.o\n"])
def test_archive_requires_one_object(native, monkeypatch, tmp_path, members):
    monkeypatch.setattr(native.subprocess, "check_output", lambda *_args, **_kw: members)
    with pytest.raises(ValueError, match="single FASTPQ codegen unit"):
        native.object_bytes(tmp_path / "test.rlib")


def test_check_compares_words_and_resolved_calls(charge, tmp_path, monkeypatch, capsys):
    obj, image = tmp_path / "test.o", tmp_path / "Image.lean"
    obj.write_bytes(mach_o())
    monkeypatch.setattr(charge, "TARGET", image)
    monkeypatch.setattr(sys, "argv", ["native", str(obj), "--emit", str(image)])
    charge.main()
    assert "(1,.copy)" in image.read_text()
    monkeypatch.setattr(sys, "argv", ["native", str(obj)])
    charge.main()
    assert "3 words and 1 relocated calls" in capsys.readouterr().out
    for changed in (mach_o(words=(NOP, 0xAA0103E0, BL, RET, BL)),
                    mach_o(callee="__Unwind_Resume"), mach_o(callee="other_memcpy")):
        obj.write_bytes(changed)
        with pytest.raises(SystemExit) as status:
            charge.main()
        assert status.value.code == 2
        assert "words or relocation targets differ" in capsys.readouterr().err


def test_compiled_rlib_matches_lean(native):
    path = os.environ.get("FASTPQ_TEST_RLIB")
    if not path:
        pytest.skip("set FASTPQ_TEST_RLIB to the unlinked single-unit arm64 rlib")
    routines = list(native.extract(native.object_bytes(Path(path).resolve())))
    assert native.render(routines) == native.TARGET.read_text(encoding="utf-8")
    assert len(routines) == 8
    assert sum(len(words) for _, _, words, _ in routines) == 317
    assert sum(len(labels) for _, _, _, labels in routines) == 27
