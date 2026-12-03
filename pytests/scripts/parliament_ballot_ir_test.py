"""Drift and fail-closed controls for the compiler-to-Lean jury decision gate."""

import importlib
from pathlib import Path
import sys

import pytest

FORMAL = Path(__file__).resolve().parents[2] / "scripts/formal"


@pytest.fixture(scope="module")
def compiler():
    sys.path.insert(0, str(FORMAL))
    try:
        yield importlib.import_module("parliament_ballot_ir")
    finally:
        sys.path.remove(str(FORMAL))


@pytest.fixture(scope="module")
def source(compiler):
    return compiler.rust_source()


def test_ballot_checked_and_unchecked_match_reviewed_ir(compiler, source):
    expected = compiler.OUTPUT.read_text()
    for checked in (False, True):
        ir = compiler.compile_ir(source, checked)
        assert compiler.Graph(ir, "ballot").lean("decisionIR") in expected
        assert compiler.Graph(ir, "ballot_quorum").lean("quorumIR") in expected


@pytest.mark.parametrize(("before", "after"), [
    ("accepted < floor", "accepted <= floor"),
    ("margin < decisive", "margin <= decisive"),
    ("aye >= quorum", "aye > quorum"),
    ("quotient * 2", "quotient * 1"),
])
def test_production_boundary_changes_are_detected(compiler, source, before, after):
    assert source.count(before) == 1
    llvm = compiler.compile_ir(source.replace(before, after), True)
    try:
        result = compiler.Graph(llvm, "ballot").lean("decisionIR")
    except compiler.Unsupported:
        return
    assert result not in compiler.OUTPUT.read_text()


def test_unreviewed_ir_instruction_fails_closed(compiler, source):
    ir = compiler.compile_ir(source, True)
    assert "udiv i32" in ir
    with pytest.raises(compiler.Unsupported):
        compiler.Graph(ir.replace("udiv i32", "sdiv i32"), "ballot_quorum")


def test_operand_flags_and_phi_edges_are_checked(compiler, source):
    ir = compiler.compile_ir(source, True)
    baseline = compiler.Graph(ir, "ballot").lean("decisionIR")
    assert compiler.Graph(ir.replace("zext nneg", "zext"), "ballot").lean("decisionIR") != baseline
    with pytest.raises(compiler.Unsupported, match="phi"):
        compiler.Graph(ir.replace("[ true, %bb2 ]", "[ true, %missing ]"), "ballot").lean("decisionIR")


def test_commented_path_cannot_validate_a_redirected_module(compiler, tmp_path, monkeypatch):
    for path in ("crates/iroha_data_model/src/lib.rs", compiler.GOV + "mod.rs", compiler.BALLOT):
        file = tmp_path / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text((compiler.ROOT / path).read_text())
    lib = tmp_path / "crates/iroha_data_model/src/lib.rs"
    attr = '#[path = "governance/types.rs"]'
    assert lib.read_text().count(attr) == 1
    lib.write_text(lib.read_text().replace(attr, '// ' + attr + '\n#[path = "elsewhere.rs"]'))
    monkeypatch.setattr(compiler, "ROOT", tmp_path)
    with pytest.raises(compiler.Unsupported, match="does not load the reviewed types"):
        compiler.check_sources()
