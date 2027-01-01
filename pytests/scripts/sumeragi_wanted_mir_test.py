"""Normal-path MIR controls for wanted-body lookup, original custody and configuration."""

import os
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/formal"))
import sumeragi_wanted_mir as gate


@pytest.fixture(scope="module")
def actual(request):
    retained = os.environ.get("SUMERAGI_REDUCER_MIR")
    mir = Path(retained).read_text(encoding="utf-8") if retained else request.getfixturevalue("sumeragi_reducer_mir")
    return gate.programs(mir)


def test_production_normal_paths_match(actual):
    assert gate.translate(actual) == gate.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize(
    ("name", "original", "substitute"),
    [
        ("wanted", "&Core.wants; _8 = &_3;", "&Core.wants; _8 = &_19;"),
        ("wanted", "Some(copy _3)", "Some(copy _19)"),
        ("wanted", "copy Want.height; _23 = Core::config", "copy BlockHeader.height; _23 = Core::config"),
        ("wanted", "@different { block: copy _2 }", "@different { block: copy _10 }"),
        ("different", "source(copy _7)", "source(copy _2)"),
        ("wanted", "is_none_or::<@different>", "is_some_and::<@different>"),
        (
            "pool",
            "::<impl ByteSequence<SharedBytes<PayloadDomain>>>",
            "::<impl ByteSequence<SharedBytes<AvailabilityDomain>>>",
        ),
        ("pool", "0: bb3, otherwise: bb2", "0: bb2, otherwise: bb3"),
        ("bytes", "(*_3) as Admitted).0", "(*_3) as Admitted).1"),
        ("bytes", "belongs_to(copy _5, copy _2)", "belongs_to(copy _5, copy _1)"),
        ("sourceConfig", "&AvailabilitySource.config", "&AvailabilitySource.block_hash"),
        ("sourceConfig", "<SourceConfig as Deref>::deref", "<SourceConfig as Borrow>::borrow"),
        ("sourceDeref", "0: bb3, 1: bb2", "0: bb2, 1: bb3"),
        ("sourceDeref", "(*_3) as Shared).0", "(*_3) as Shared).1"),
        ("sourceDeref", "_2 = copy _7;", "_2 = copy _5;"),
        ("hash", "BlockHeader::hash(move _3, copy _2)", "BlockHeader::hash(move _3, copy _1)"),
        ("config", "ConfigSlot::ready)", "ConfigSlot::pending)"),
        ("ready", "0: bb3, 1: bb2", "0: bb2, 1: bb3"),
    ],
)
def test_changed_origins_and_calls_are_rejected(actual, name, original, substitute):
    assert actual[name].count(original) == 1
    with pytest.raises(gate.Unsupported):
        gate.translate(actual | {name: actual[name].replace(original, substitute)})


@pytest.mark.parametrize(
    ("name", "original", "substitute", "condition"),
    [
        ("wanted", "Ne(move _12, move _14)", "Eq(move _12, move _14)", "p.header.height == height"),
        ("wanted", "ne(move _18, move _21)", "eq(move _18, move _21)", "p.source.instanceId == a.instanceId"),
        ("different", "ne(move _3, move _6)", "eq(move _3, move _6)", "p.source.config == current"),
    ],
)
def test_equality_changes_the_generated_guard(actual, name, original, substitute, condition):
    assert actual[name].count(original) == 1
    changed = gate.translate(actual | {name: actual[name].replace(original, substitute)})
    assert changed != gate.translate(actual) and condition in changed
