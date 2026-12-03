"""Controls for translating compiled Sumeragi rules into Lean word expressions."""

import importlib
import sys
from pathlib import Path

import pytest


@pytest.fixture
def ir(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_arithmetic_ir")


def program(instructions, attributes=None, head="i64 @ir_quorum(i64 %n)"):
    suffix = "" if attributes is None else " #0"
    group = "" if attributes is None else f"attributes #0 = {{ {attributes} }}\n"
    return f"define {head}{suffix} {{\nstart:\n{instructions}\n}}\n{group}"


def test_compiled_programs_match(ir):
    assert ir.generate() == ir.OUTPUT.read_text(encoding="utf-8")


def test_refuses_an_unpinned_compiler(ir, monkeypatch):
    monkeypatch.setattr(ir.subprocess, "check_output", lambda *args, **kwargs: "release: unpinned\n")
    with pytest.raises(ir.Unsupported, match="repository toolchain"):
        ir.generate()


@pytest.mark.parametrize("body", [
    "%x = sub nsw i64 %n, 7\nret i64 %x",
    "%x = udiv exact i64 %n, 7\nret i64 %x",
    "%x = udiv i64 %n, 0\nret i64 %n",
    "%x = zext i32 %n to i64\nret i64 %x",
    "%x = sub i64 %missing, 3\nret i64 %x",
    "%x = sub i64 %n, 3\n%x = sub i64 %x, 1\nret i64 %x",
    "%x = add i64 %n, 1\nret i64 %x",
    "ret i64 %n\nbb1:\nunreachable",
    "ret i64 undef",
])
def test_unsupported_ir_is_rejected(ir, body):
    with pytest.raises(ir.Unsupported):
        ir.translate(program(body), "quorum", "quorum")


@pytest.mark.parametrize("attribute", ["noreturn", "alwaysinline noinline"])
def test_unreviewed_function_attributes_are_rejected(ir, attribute):
    with pytest.raises(ir.Unsupported):
        ir.translate(program("ret i64 %n", attribute), "quorum", "quorum")


def test_poison_flags_and_ssa_inputs_survive_translation(ir):
    instructions = "%difference = sub nuw i64 7, %n\nret i64 %difference"
    translated = ir.translate(program(instructions), "quorum", "quorum")
    assert ".sub true (.lit 7) v0" in translated
    assert ".sub false v0 (.lit 7)" in ir.translate(
        program(instructions.replace("nuw ", "").replace("7, %n", "%n, 7")), "quorum", "quorum"
    )


def test_range_conditions_survive_and_input_domains_fail_closed(ir):
    head = "noundef range(i64 1, 12) i64 @ir_quorum(i64 noundef %n)"
    assert "(.range 1 12 v0)" in ir.translate(program("ret i64 %n", head=head), "quorum", "quorum")
    for bad in [head.replace("1, 12", "12, 1"), head.replace("(i64 noundef %n", "(i64 range(i64 0, 5) %n")]:
        with pytest.raises(ir.Unsupported):
            ir.translate(program("ret i64 %n", head=bad), "quorum", "quorum")


def test_source_changes_flow_into_compiler_output(ir):
    source = ir.rust_source()
    assert source.count("n.saturating_sub(1) / 3") == 1
    changed = ir.compile_ir(source.replace("n.saturating_sub(1) / 3", "n.saturating_sub(1) / 5"), True)
    output = ir.translate(changed, "fault_threshold", "fault_threshold")
    assert "(.lit 5)" in output
    assert output not in ir.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize("alteration", ['#[path = "alternate.rs"]', '#[cfg(test)]', 'mod hidden {'])
def test_crate_must_load_the_reviewed_modules(ir, alteration):
    with pytest.raises(ir.Unsupported):
        ir.check_module_links("pub mod api;\npub mod types;\n" + alteration + "\npub mod pacemaker;")


@pytest.mark.parametrize("prefix", ["#[cfg(test)]", "mod test {", "use widths::*;", "type usize = u32;"])
def test_isolation_rejects_alternate_scope(ir, prefix):
    with pytest.raises(ir.Unsupported):
        ir.check_quorum_scope(f"use core::fmt;\n{prefix}\npub const fn quorum(n: usize)", 3)


def test_check_detects_stale_generated_lean(ir, monkeypatch, tmp_path):
    stale = tmp_path / "ArithmeticPrograms.lean"
    stale.write_text("stale\n", encoding="utf-8")
    monkeypatch.setattr(ir, "OUTPUT", stale)
    monkeypatch.setattr(ir, "generate", lambda: "derived\n")
    monkeypatch.setattr(sys, "argv", ["checker", "--check"])
    with pytest.raises(SystemExit) as failure:
        ir.main()
    assert failure.value.code == 1
    assert stale.read_text(encoding="utf-8") == "stale\n"
