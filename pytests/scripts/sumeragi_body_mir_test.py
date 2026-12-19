"""Check body custody, the original request key and the delayed flush call in production MIR."""

import importlib
import re
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_body_mir")


def test_native_body_program(gate, sumeragi_reducer_mir):
    assert gate.generate(sumeragi_reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize(("name", "pattern", "change"), [
    ("on_body", r"::put_body\(copy _1, copy _\d+, move _\d+\)", "::put_body(copy _1, copy _2, move _2)"),
    ("put_body", r"Action::StoreBody \{ block: move _\d+ \}", "Action::StoreBody { block: move _2 }"),
    ("put_body", r"(AvailableBody>::insert\(move _\d+, )copy _2", r"\1copy _3"),
    ("put_body", r"(Want>::remove::<Hash32>\(move _\d+, )copy _\d+", r"\1copy _3"),
    ("after_body", r"::flush_pending_apply\(copy _1\)", "::maybe_execute(copy _1)"),
])
def test_shifted_body_operands_are_rejected(gate, sumeragi_reducer_mir, name, pattern, change):
    owner, signature = {
        "on_body": (gate.SYNC, "(_1: &mut Core, _2: AvailableBody) -> ()"),
        "put_body": (gate.PROPOSAL, "(_1: &mut Core, _2: Hash32, _3: AvailableBody) -> ()"),
        "after_body": (gate.SYNC, "(_1: &mut Core, _2: Hash32) -> ()"),
    }[name]
    item = gate.method(sumeragi_reducer_mir, owner, name, signature)
    shifted, n = re.subn(pattern, change, item, count=1)
    assert n == 1
    with pytest.raises(gate.Unsupported):
        gate.programs(sumeragi_reducer_mir.replace(item, shifted))


def test_removing_the_accepted_flush_changes_the_program(gate, sumeragi_reducer_mir):
    item = gate.method(sumeragi_reducer_mir, gate.SYNC, "on_body", "(_1: &mut Core, _2: AvailableBody) -> ()")
    shortened, n = re.subn(r"_\d+ = machine::sync::<impl Core>::after_body\([^()]+\) -> "
                           r"\[return: (bb\d+), unwind: bb\d+\];", r"goto -> \1;", item)
    assert n == 1
    changed = gate.programs(sumeragi_reducer_mir.replace(item, shortened))
    assert all("flush" not in ops for _, _, ops in changed)


def test_post_insert_lookup_cannot_reuse_initial_membership(gate, sumeragi_reducer_mir):
    item = gate.method(sumeragi_reducer_mir, gate.PROPOSAL, "put_body",
                       "(_1: &mut Core, _2: Hash32, _3: AvailableBody) -> ()")
    # Route the return from the insertion through a second membership check.
    # Its result on a fresh insertion differs from the entry observation.
    graph = gate.blocks(item)
    def locate(name):
        return next(k for k, lines in graph.items() if name in lines[-1])

    entry = locate("::contains_key")
    insert = locate("::insert")
    target = re.search(r"return: (bb\d+)", graph[insert][-1])[1]
    extra = "    bb900: {\n" + "\n".join("        " + line for line in graph[entry]) + "\n    }"
    extra = re.sub(r"return: bb\d+", "return: " + target, extra)
    call = graph[insert][-1]
    mutated = item.replace(call, call.replace("return: " + target, "return: bb900"))
    mutated = mutated[:-2] + "\n" + extra + "\n}"
    with pytest.raises(gate.Unsupported, match="membership"):
        gate.programs(sumeragi_reducer_mir.replace(item, mutated))
