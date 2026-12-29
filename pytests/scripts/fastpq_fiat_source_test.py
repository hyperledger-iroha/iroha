"""Check source provenance, extraction coverage, and rejection of unmodelled Fiat code."""

import importlib
from pathlib import Path
import re
import sys

import pytest


@pytest.fixture
def fiat(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_fiat_source")


@pytest.fixture
def locked(fiat):
    try:
        return fiat.archive()
    except FileNotFoundError as error:
        if ".crate in " not in str(error):
            raise
        pytest.skip(str(error))


def test_checksum_before_parsing(fiat, tmp_path):
    archive = tmp_path / "fiat.crate"
    archive.write_bytes(b"not a Cargo archive")
    with pytest.raises(ValueError, match="differs from Cargo.lock"):
        fiat.archive(archive)


def test_exact_checked_modules(fiat, locked):
    rust, crate = locked
    generated = fiat.generate(rust, crate)
    assert generated.encode() == fiat.TARGET.read_bytes()
    for name, (args, result, _) in fiat.ITEMS.items():
        lines = fiat.body(rust, name, args, result)
        ids = [line.split()[1].rstrip(":") for line in lines if line.startswith("let ")]
        lean = fiat.function(rust, name)
        assert re.findall(r"let (x\d+) : Word", lean) == ids
        assert re.findall(r"have (x\d+) :=", lean) == ids
        assert len(lines) == len(ids) + 5
        assert f"theorem {name}_eq " in lean
    emitted = fiat.output_module(rust)
    assert emitted.encode() == fiat.OUTPUT.read_bytes()
    assert re.findall(r"let x(\d+) : Word", emitted) == list(map(str, range(22, 92)))
    assert emitted.count(":= FiatNormalize.next ") == 32
    for helper in ("addcarryx_u51", "subborrowx_u51", "cmovznz_u64"):
        assert fiat.helper(rust, helper) in emitted


@pytest.mark.parametrize("old,new", [
    ("let x1:", "let x1: u64 = 0;\n  unreachable!();\n  let x1:"),
    ("let x1: u64", "let x1: u8"),
    ("let x2:", "let x1:"),
    ("index(2)", "index(5)"),
    ("index_mut(1)", "index_mut(0)"),
])
def test_unknown_or_mistyped_statement(fiat, locked, old, new):
    rust, _ = locked
    signature = "pub const fn fiat_25519_relax("
    before, after = rust.split(signature)
    changed = before + signature + after.replace(old, new, 1)
    with pytest.raises(ValueError):
        fiat.function(changed, "relax")


def test_expression_widths_and_signed_casts(fiat):
    w = fiat.Term(64, "a", "ha")
    env = {"a": w, "b": fiat.Term(8, "b", "hb")}
    assert fiat.expr("((a as u128) << 0x8)", env).code == "(FiatWord.shl (cast 128 a) 8)"
    with pytest.raises(ValueError, match="mixed word widths"):
        fiat.expr("(a + b)", env)
    with pytest.raises(ValueError):
        fiat.expr("(a ^ b)", env)
    assert fiat.signed_expr("((x1 >> 51) as fiat_25519_i1)") == "(s 8 (x1 / 2^51))"
    with pytest.raises(ValueError):
        fiat.signed_expr("(x1 * x2)")


@pytest.mark.parametrize("old,new", [
    ("pub type fiat_25519_i1 = i8;", "pub type fiat_25519_i1 = i16;"),
    ("let mut x11: u64 = 0;", "let mut x11: u64 = 1;"),
    ("index_mut(31)", "index_mut(30)"),
    ("pub const fn fiat_25519_addcarryx_u51(", "pub fn fiat_25519_addcarryx_u51("),
])
def test_changed_serialization_schedule(fiat, locked, old, new):
    rust, _ = locked
    with pytest.raises(ValueError):
        fiat.output_module(rust.replace(old, new))


def test_cli_detects_each_stale_file(fiat, locked, tmp_path, monkeypatch):
    for name in ("TARGET", "OUTPUT"):
        monkeypatch.setattr(fiat, name, tmp_path / getattr(fiat, name).name)
    monkeypatch.setattr(sys, "argv", ["fastpq_fiat_source.py", "--write"])
    fiat.main()
    monkeypatch.setattr(sys, "argv", ["fastpq_fiat_source.py", "--check"])
    fiat.main()
    for path in (fiat.TARGET, fiat.OUTPUT):
        original = path.read_bytes()
        path.write_bytes(original + b"\n")
        with pytest.raises(SystemExit) as error:
            fiat.main()
        assert error.value.code == 2
        path.write_bytes(original)
