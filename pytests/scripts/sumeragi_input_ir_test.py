"""Compiler-derived O5 rule and fail-closed MIR translation controls."""

from pathlib import Path
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/formal"))
import sumeragi_input_ir as input_ir


@pytest.fixture(scope="module")
def mir():
    return input_ir.compile_mir(input_ir.method())


def test_current_rustc_matches_reviewed_program(mir):
    tree = input_ir.translate(mir)
    assert f"def program : Code :=\n  {tree}\n" in input_ir.OUTPUT.read_text()


@pytest.mark.parametrize(("old", "new"), [
    ("<= now", "< now"),
    ("self.now = now;", ""),
    ("Some(Event::Message { from, msg })", "Some(Event::Message { from: msg, msg: from })"),
])
def test_native_method_mutations_change_program(mir, old, new):
    method = input_ir.method()
    assert method.count(old) == 1
    changed = input_ir.compile_mir(method.replace(old, new))
    assert input_ir.translate(changed) != input_ir.translate(mir)


def test_second_pop_cannot_alias_an_earlier_event():
    method = input_ir.method().replace("return Some(event);",
        "let _other = self.local.pop_front(); return Some(event);")
    with pytest.raises(ValueError):
        input_ir.translate(input_ir.compile_mir(method))


@pytest.mark.parametrize(("old", "new"), [
    ("Local::pop_front(", "Core::pop_front("),
    ("_3 = Le(", "_3 = Unknown("),
    ("_15 = &mut _16;", "_15 = &mut _8;"),
    ("drop(_16) -> [return: bb15, unwind unreachable];", "goto -> bb15;"),
    ("goto -> bb15;", "goto -> bb0;"),
    ("bb10: {\n        unreachable;", "bb10: {\n        return;"),
    ("_11 = copy (_19.0: u64);", "_11 = copy (_19.2: u64);"),
    ("unwind unreachable", "unwind continue"),
])
def test_untranslated_machine_operations_are_rejected(mir, old, new):
    assert old in mir
    with pytest.raises((ValueError, KeyError)):
        input_ir.translate(mir.replace(old, new))


@pytest.mark.parametrize(("old", "new"), [
    ("collections::{BTreeMap, VecDeque}", "collections::BTreeMap, alternative::VecDeque"),
    ("AggregateSignature, AppliedConfig, ConfigSlot, Hash32, HeightConfig, Millis, PublicKey,",
     "AggregateSignature, AppliedConfig, ConfigSlot, Hash32, HeightConfig, PublicKey,"),
    ("use parking_lot::Mutex;", "use alternative::Mutex;"),
])
def test_opaque_interface_names_have_the_production_owners(old, new):
    source = input_ir.DRIVER.read_text()
    assert old in source
    with pytest.raises(ValueError):
        input_ir.check_interfaces(input_ir._source_code(source.replace(old, new)), input_ir.ROOT)


def test_compiled_clock_is_unsigned(tmp_path):
    relative = Path("crates/iroha_sumeragi/src/types.rs")
    path = tmp_path / relative
    path.parent.mkdir(parents=True)
    source = (input_ir.ROOT / relative).read_text()
    assert "pub type Millis = u64;" in source
    path.write_text(source.replace("pub type Millis = u64;", "pub type Millis = i64;"))
    with pytest.raises(ValueError, match="Millis"):
        input_ir.check_interfaces(input_ir._source_code(input_ir.DRIVER.read_text()), tmp_path)


@pytest.fixture(scope="module")
def handle_mir():
    return input_ir.compile_mir(input_ir.method("handle"))


def test_compiled_handle_program(handle_mir):
    steps = input_ir.translate_handle(handle_mir)
    assert f"def handleProgram : List HandleOp := {steps}\n" in input_ir.OUTPUT.read_text()


@pytest.mark.parametrize(("old", "new"), [
    ("self.core.handle(now, event)", "self.core.handle(now, Event::Tick)"),
    ("self.core.handle(now, event)", "self.core.handle(0, event)"),
    ("self.route(actions);", "drop(actions);"),
    ("self.route(actions);", "self.route(Vec::new());"),
    ("self.route(actions);", "let mut actions = actions; actions.reverse(); self.route(actions);"),
    ("self.now = now;", "self.now = 0;"),
])
def test_handle_rejects_changed_dataflow(old, new):
    body = input_ir.method("handle")
    assert old in body
    with pytest.raises((ValueError, KeyError)):
        input_ir.translate_handle(input_ir.compile_mir(body.replace(old, new)))


def test_clock_sampling_precedes_mutating_core_call(handle_mir):
    original = input_ir.method("handle")
    moved = original.replace("self.now = now;", "").replace("self.route(actions);",
                                                             "self.now = now; self.route(actions);")
    assert input_ir.translate_handle(input_ir.compile_mir(moved)) != input_ir.translate_handle(handle_mir)
