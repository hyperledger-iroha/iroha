"""Controls for every rejection family and candidate-vector handoff in the planner MIR."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def production(sumeragi_reducer_mir):
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        gate = importlib.import_module("sumeragi_plan_mir")
        mir = sumeragi_reducer_mir
        item = gate.method(mir, gate.ROUND, "applied_config_updates", gate.SIGNATURE)
        return gate, item, gate.projections(mir), mir


def test_production_candidate_program_matches(production):
    gate, _, _, mir = production
    assert gate.generate(mir) == gate.OUTPUT.read_text()


@pytest.mark.parametrize(("old", "new"), [
    ("Core::config(copy _1, copy _2)", "Core::config(copy _1, const 0_u64)"),
    ("[0: bb4, 1: bb5, otherwise: bb3]", "[0: bb5, 1: bb4, otherwise: bb3]"),
    ("[0: bb13, 1: bb14, otherwise: bb3]", "[0: bb14, 1: bb13, otherwise: bb3]"),
    ("[0: bb17, 1: bb18, otherwise: bb3]", "[0: bb18, 1: bb17, otherwise: bb3]"),
    ("_28 = HeightConfig::same_authority(copy _31, copy _8)", "_28 = HeightConfig::same_authority(copy _31, copy _31)"),
    ("_73 = Eq(move _74, copy _2)", "_73 = Ne(move _74, copy _2)"),
    ("[1: bb50, 0: bb48, otherwise: bb3]", "[1: bb48, 0: bb50, otherwise: bb3]"),
    ("_48 = (copy _22, move _49)", "_48 = (copy _14, move _49)"),
    ("_79 = ConfigSlot::Ready(move _80)", "_79 = ConfigSlot::Ready(move _51)"),
    ("_85 = &_23;", "_85 = &_25;"),
    ("_217 = copy _216 as usize (Transmute)", "_2 = copy _216 as usize (Transmute)"),
    ("_0 = std::option::Option::<std::vec::Vec<(u64, ConfigSlot)>>::None;\n        goto -> bb82;",
     "_0 = std::option::Option::<std::vec::Vec<(u64, ConfigSlot)>>::None;\n        goto -> bb59;"),
])
def test_changed_config_guards_operands_branches_and_handoff_fail_closed(production, old, new):
    gate, item, layout, _ = production
    assert item.count(old) == 1
    with pytest.raises(gate.Unsupported):
        gate.translate(item.replace(old, new), layout)


@pytest.mark.parametrize(("old", "new", "projected"), [
    ("_16 = core::num::<impl u64>::checked_add(copy _2, const 1_u64)",
     "_16 = core::num::<impl u64>::checked_add(copy _2, const 3_u64)", "nextHeight ← ahead h 3"),
    ("_20 = core::num::<impl u64>::checked_add(copy _2, const 2_u64)",
     "_20 = core::num::<impl u64>::checked_add(copy _2, const 1_u64)", "later ← ahead h 1"),
    ("checked_add(move _39, const 1_u64)", "checked_add(move _39, const 4_u64)", "ahead current.epoch.last 4"),
    ("= [move _78, move _81];", "= [move _81, move _78];",
     "return [(later, .ready afterNext), (nextHeight, .ready next)]"),
])
def test_native_stride_and_output_order_are_emitted(production, old, new, projected):
    gate, item, layout, _ = production
    assert item.count(old) == 1
    assert projected in gate.render(*gate.translate(item.replace(old, new), layout))
