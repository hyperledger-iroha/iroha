"""Negative controls for the final applied_config_updates candidate scan."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_plan_validation_mir")


# Relevant normal blocks produced by rustc, starting at both candidate
# constructors. Earlier guards and array construction belong to the prefix.
FIXTURE = """bb3: unreachable;
bb37: _140 = const false; | goto -> bb59;
bb58: _138 = const false; | _139 = const false; | goto -> bb59;
bb59: _85 = &_23; | _84 = <&std::vec::Vec<(u64, ConfigSlot)> as IntoIterator>::into_iter(move _85) -> [return: bb60, unwind: bb84];
bb60: _86 = move _84; | goto -> bb61;
bb61: _88 = &mut _86; | _87 = <std::slice::Iter<'_, (u64, ConfigSlot)> as Iterator>::next(copy _88) -> [return: bb62, unwind: bb84];
bb62: _89 = discriminant(_87); | switchInt(move _89) -> [0: bb64, 1: bb63, otherwise: bb3];
bb63: _129 = no_retag copy ((_87 as Some).0: &(u64, types::ConfigSlot)); | _90 = &((*_129).0: u64); | _130 = no_retag copy ((_87 as Some).0: &(u64, types::ConfigSlot)); | _91 = &((*_130).1: types::ConfigSlot); | _92 = discriminant((*_91)); | switchInt(move _92) -> [0: bb65, 1: bb69, otherwise: bb3];
bb64: _112 = move _23; | _0 = std::option::Option::<std::vec::Vec<(u64, ConfigSlot)>>::Some(move _112); | goto -> bb83;
bb65: _93 = &(((*_91) as Ready).0: types::HeightConfig); | _96 = validate_height(copy _93, const core::num::<impl u64>::MAX) -> [return: bb66, unwind: bb84];
bb66: _95 = &_96; | _94 = std::result::Result::<(), ConfigError>::is_err(move _95) -> [return: bb67, unwind: bb84];
bb67: switchInt(move _94) -> [0: bb69, otherwise: bb68];
bb68: _0 = std::option::Option::<std::vec::Vec<(u64, ConfigSlot)>>::None; | goto -> bb77;
bb69: _98 = &((*_1).16: std::collections::BTreeMap<u64, types::ConfigSlot>); | _97 = BTreeMap::<u64, ConfigSlot>::get::<u64>(move _98, copy _90) -> [return: bb70, unwind: bb84];
bb70: _99 = discriminant(_97); | switchInt(move _99) -> [1: bb71, 0: bb61, otherwise: bb3];
bb71: _100 = copy ((_97 as Some).0: &types::ConfigSlot); | _101 = (copy _100, copy _91); | _131 = no_retag copy (_101.0: &types::ConfigSlot); | _103 = discriminant((*_131)); | switchInt(move _103) -> [1: bb72, 0: bb73, otherwise: bb3];
bb72: _132 = no_retag copy (_101.1: &types::ConfigSlot); | _102 = discriminant((*_132)); | switchInt(move _102) -> [0: bb74, 1: bb73, otherwise: bb3];
bb73: _110 = &_100; | _111 = &_91; | _109 = <&ConfigSlot as PartialEq>::eq(move _110, move _111) -> [return: bb75, unwind: bb84];
bb74: _133 = no_retag copy (_101.0: &types::ConfigSlot); | _104 = &(((*_133) as PendingBoundary).0: u64); | _105 = &_104; | _134 = no_retag copy (*_105); | _107 = copy (*_134); | _108 = copy ((*_3).2: u64); | _106 = Eq(move _107, move _108); | switchInt(move _106) -> [0: bb73, otherwise: bb61];
bb75: switchInt(move _109) -> [0: bb76, otherwise: bb61];
bb76: _0 = std::option::Option::<std::vec::Vec<(u64, ConfigSlot)>>::None; | goto -> bb77;
bb77: drop(_23) -> [return: bb82, unwind: bb106];
bb82: _141 = discriminant(_4); | switchInt(move _141) -> [0: bb86, 1: bb92, otherwise: bb3];
bb83: return;
bb86: switchInt(copy _135) -> [0: bb83, otherwise: bb87];
bb87: drop(((_4 as Continuation).0: types::ConfigSlot)) -> [return: bb83, unwind continue];
bb90: switchInt(copy _136) -> [0: bb83, otherwise: bb91];
bb91: drop(((_4 as Boundary).1: types::HeightConfig)) -> [return: bb83, unwind continue];
bb92: switchInt(copy _137) -> [0: bb90, otherwise: bb93];
bb93: drop(((_4 as Boundary).0: types::HeightConfig)) -> [return: bb90, unwind: bb88];
bb128: _23 = std::boxed::box_assume_init_into_vec_unsafe::<(u64, ConfigSlot), 1>(copy _47) -> [return: bb37, unwind: bb99];
bb132: _23 = std::boxed::box_assume_init_into_vec_unsafe::<(u64, ConfigSlot), 2>(copy _77) -> [return: bb58, unwind: bb95];"""


def lower(gate, fixture):
    graph = {}
    for line in fixture.splitlines():
        block, rows = line.split(": ", 1)
        graph[block] = rows.split(" | ")
    layout = {"Core": {"configs": 16}, "BlockHeader": {"height": 2}, "ConfigSlot::PendingBoundary": {"boundary_height": 0}}
    return gate.lower(graph, layout, (0, 1))


def test_full_fixture_matches_production_validation(gate):
    assert lower(gate, FIXTURE) == ("is_err", "Eq", "eq")
    for old, new, index, expected in [("::is_err(", "::is_ok(", 0, "is_ok"),
                                      ("_106 = Eq(", "_106 = Ne(", 1, "Ne"),
                                      ("as PartialEq>::eq(", "as PartialEq>::ne(", 2, "ne")]:
        assert lower(gate, FIXTURE.replace(old, new))[index] == expected


def test_discriminants_follow_the_actual_slot_declaration(gate):
    pending = "PendingBoundary { predecessor: EpochId, boundary_height: u64, }"
    assert gate.tags("pub enum ConfigSlot { Ready(HeightConfig), " + pending + ", }") == (0, 1)
    assert gate.tags("pub enum ConfigSlot { " + pending + ", Ready(HeightConfig), }") == (1, 0)
    with pytest.raises(gate.Unsupported):
        gate.tags("pub enum ConfigSlot { Ready(HeightConfig), #[cfg(test)] " + pending + ", }")


@pytest.mark.parametrize(("old", "new"), [
    ("_23 = std::boxed::box_assume_init_into_vec_unsafe::<(u64, ConfigSlot), 2>", "_22 = std::boxed::box_assume_init_into_vec_unsafe::<(u64, ConfigSlot), 2>"),
    ("_85 = &_23;", "_85 = &_22;"), ("as Iterator>::next(", "as Iterator>::next_back("),
    ("_90 = &((*_129).0:", "_90 = &((*_129).1:"), ("_91 = &((*_130).1:", "_91 = &((*_130).0:"),
    ("_93 = &(((*_91)", "_93 = &(((*_100)"), ("const core::num::<impl u64>::MAX", "copy _2"),
    ("0: bb69, otherwise: bb68", "0: bb68, otherwise: bb69"),
    ("get::<u64>(move _98, copy _90)", "get::<u64>(move _98, copy _2)"),
    ("1: bb71, 0: bb61", "1: bb71, 0: bb64"), ("_101 = (copy _100, copy _91)", "_101 = (copy _91, copy _100)"),
    ("_104 = &(((*_133) as PendingBoundary).0:", "_104 = &(((*_133) as PendingBoundary).1:"),
    ("_108 = copy ((*_3).2: u64);", "_108 = copy _2;"),
    ("0: bb73, otherwise: bb61", "0: bb61, otherwise: bb73"),
    ("_110 = &_100;", "_110 = &_91;"), ("_111 = &_91;", "_111 = &_100;"),
    ("0: bb76, otherwise: bb61", "0: bb76, otherwise: bb64"),
    ("_112 = move _23;", "_112 = move _84;"), ("::Some(move _112)", "::Some(move _23)"),
    ("drop(_23) -> [return: bb82", "drop(_23) -> [return: bb59"),
    ("bb83: return;", "bb83: _0 = std::option::Option::<std::vec::Vec<(u64, ConfigSlot)>>::None; | return;"),
])
def test_changed_ownership_operands_and_early_validation_exit_fail_closed(gate, old, new):
    assert old in FIXTURE
    with pytest.raises(gate.Unsupported):
        lower(gate, FIXTURE.replace(old, new))
