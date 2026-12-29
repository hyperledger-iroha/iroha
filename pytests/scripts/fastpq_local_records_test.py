"""Check the serial q77 return record replay and its LLVM store reader."""

import importlib
from pathlib import Path
import shutil

import pytest


@pytest.fixture
def records(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_local_records")


def test_exact_slices(records):
    harness = records.source()
    assert "let trace = trace_current" in harness
    assert "fn decode_tape(tape:" in harness
    assert "phase_roots = (0..period)" in harness
    with pytest.raises(ValueError):
        records.statement("x=x+x;", "x", ";")


STORE = "  store i64 -9223372036854775806, ptr %_0, align 8"
IR = "define void @completed_phase(ptr %_0) {\nstart:\n" + STORE + "\n  ret void\n}\n"


def test_phase(records):
    assert records.phase(IR) == 2**63 + 2
    assert records.phase(IR.replace(STORE, STORE + ", !dbg !314")) == 2**63 + 2


@pytest.mark.parametrize("ir", [
    IR + IR,
    IR.replace(STORE, ""),
    IR.replace(STORE, STORE + "\n" + STORE),
    IR.replace("ptr %_0", "ptr %_1"),
    IR.replace("store i64", "store i32"),
    IR.replace("align 8", "align 4"),
])
def test_wrong_layout(records, ir):
    with pytest.raises(ValueError):
        records.phase(ir)


@pytest.mark.parametrize("field", range(16))
def test_each_field_matters(records, field):
    values = [str(i) for i in range(16)]
    original = " ".join(values)
    records.compare(original, original)
    values[field] = "99"
    with pytest.raises(ValueError):
        records.compare(original, " ".join(values))


@pytest.mark.skipif(not shutil.which("cargo"), reason="requires cached Cargo dependencies")
def test_pinned_decoder(records, tmp_path):
    records.compare(records.observe(tmp_path),
                    "301 301 64 512 8 77 77 4 923 923 32 448 2 0 40 9223372036854775810")
