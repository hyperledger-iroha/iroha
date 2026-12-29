"""Regenerate the vote-pool program and exercise its MIR trust boundary."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_pool_mir")


def replace_in_item(mir, header, old, new):
    """Require one mutation at one instruction in the named function."""
    items = [line for line in mir.splitlines()
             if line.startswith("fn ") and header in line]
    assert len(items) == 1, (header, items)
    start = mir.index(items[0])
    end = mir.index("\n}", start) + 2
    body = mir[start:end]
    assert body.count(old) == 1, (header, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


def test_regenerates(gate, sumeragi_reducer_mir):
    assert gate.program(sumeragi_reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize("owner", ["Held", "predecessor::Held"])
def test_observer_requires_the_machine_proposal_owner(gate, sumeragi_reducer_mir, owner):
    """Even the observer's unreachable proposal read must name the reducer type."""
    mutated = replace_in_item(
        sumeragi_reducer_mir, "::try_prepare(_1: &mut Core",
        "Option::<machine::Held>::as_ref(move _19)",
        f"Option::<{owner}>::as_ref(move _19)",
    )
    with pytest.raises(gate.Unsupported, match="unknown observer opcode"):
        gate.observer_body(mutated, "try_prepare", "machine/proposal")


@pytest.mark.parametrize(("header", "operand", "frame"), [
    ("::signer(_1: &Core)", "Option::<Me>::filter::<", "signer"),
    ("::my_index(_1: &Core)", "const ZeroSized: ", "myIndex"),
    ("::report(_1: &mut Core", "as Iterator>::filter::<", "report"),
])
def test_frame_rejects_foreign_closure(gate, sumeragi_reducer_mir, header, operand, frame):
    """A closure at the same line and column in a different module has a different owner."""
    owner = operand + "{closure@crates/iroha_sumeragi/src/machine/"
    mutated = replace_in_item(sumeragi_reducer_mir, header, owner + "mod.rs:", owner + "votes.rs:")
    with pytest.raises(gate.Unsupported, match=rf"{frame} bb\d+ frame projection"):
        gate.project_frames(mutated)


@pytest.mark.parametrize(("header", "old", "new"), [
    # Treat an already occupied slot as free. This would overwrite custody.
    ("::pool_insert(_1: &mut Core", "0: bb3, otherwise: bb19", "0: bb3, otherwise: bb3"),
    # Neither allocation ownership nor replacement cleanup may redirect a vote.
    ("::insert(_1: &mut Pools", "drop((*_17)) -> [return: bb7, unwind: bb8]",
     "drop((*_17)) -> [return: bb9, unwind: bb8]"),
    ("::insert(_1: &mut Pools", "bb8 (cleanup): {\n        (*_17) = move _18;",
     "bb8 (cleanup): {\n        (*_17) = std::option::Option::<Vote>::None;"),
    ("::insert(_1: &mut Pools", "switchInt(copy _20) -> [0: bb11, otherwise: bb13]",
     "switchInt(copy _20) -> [0: bb13, otherwise: bb11]"),
    ("fn form_qc::{closure#1}", "<IndividualWire as Clone>::clone(move _3)",
     "other_signature(move _3)"),
    ("::route(_1: &mut Core", "_26 = <Vote as Clone>::clone(copy _2)",
     "_26 = other_vote(copy _2)"),
    ("::clone(_1: &Vote) -> Vote", "height: move _8, view: move _10",
     "height: move _10, view: move _8"),
    ("::clone(_1: &signatures::Storage) -> signatures::Storage",
     "_0 = signatures::Storage::Pq(move _6)", "_0 = other_signature(move _6)"),
    # Suppress the duplicate check while keeping set and padding validation.
    ("fn form_qc(", "0: bb45, otherwise: bb48", "0: bb45, otherwise: bb45"),
    # A full quorum can no longer form when this comparison includes equality.
    ("::try_form_qc(_1: &mut Core", "_14 = Lt(move _15, copy _12)", "_14 = Le(move _15, copy _12)"),
    # Call try_commit even after try_prepare left the original height.
    ("::raise_stage(_1: &mut Core", "0: bb27, otherwise: bb26", "0: bb26, otherwise: bb26"),
    ("::on_vote(_1: &mut Core", "0: bb39, otherwise: bb49", "0: bb39, otherwise: bb39"),
    ("fn form_qc(", "_22 = Gt(move _23, copy _11)", "_22 = Ge(move _23, copy _11)"),
    # Both fields are u64s. A type-only checker would accept this preimage.
    ("::preimage(_1: &Vote)", "_6 = copy ((*_1).4: u64);", "_6 = copy ((*_1).3: u64);"),
    ("::signers_in_view(_1: &Pools", "(*_39) = const true;", "(*_39) = const false;"),
    ("::value(_1: &Vote)", "_3 = copy ((*_1).6: types::Hash32);", "_3 = copy ((*_1).5: types::Hash32);"),
    ("::try_commit(_1: &mut Core", "1: bb2, 0: bb17, otherwise: bb18", "1: bb17, 0: bb2, otherwise: bb18"),
    ("::set::{closure#0}(_1: {closure@crates/iroha_sumeragi/src/types.rs:", "BitOr(copy (*_2), move _3)",
     "BitXor(copy (*_2), move _3)"),
    ("::is_well_formed(_1: &types::Bitmap", "Eq(move _14, const 0_u8)", "Eq(move _14, const 1_u8)"),
    ("fn vote_preimage(", "Hash32::as_bytes(copy _7)", "Hash32::as_bytes(copy _6)"),
    ("::verifier(_1: &Core, _2: &HeightConfig)", "_4 = &((*_1).3: types::Hash32);", "_4 = &((*_1).4: types::Hash32);"),
    ("::proxy_tail(_1: &Round)", "SubWithOverflow(copy _5, const 1_usize)", "SubWithOverflow(copy _5, const 0_usize)"),
])
def test_check_rejects_changed_semantics(
    gate, sumeragi_reducer_mir, monkeypatch, header, old, new
):
    mutated = replace_in_item(sumeragi_reducer_mir, header, old, new)
    monkeypatch.setattr(gate.mir_reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_changed_quorum_and_preimage_reach_lean(gate, sumeragi_reducer_mir):
    mirrors = replace_in_item(sumeragi_reducer_mir, "::try_form_qc(_1: &mut Core",
                              "_14 = Lt(move _15, copy _12)", "_14 = Le(move _15, copy _12)")
    assert "(votes.length ≤ q)" in gate.callers_program(mirrors)
    mirrors = replace_in_item(sumeragi_reducer_mir, "::preimage(_1: &Vote)",
                              "_6 = copy ((*_1).4: u64);", "_6 = copy ((*_1).3: u64);")
    assert "x.fields.height, x.fields.height" in gate.crypto_program(mirrors)


@pytest.mark.parametrize(("header", "old", "new"), [
    ("::on_vote(_1: &mut Core", "        resume;", "        opaque_pool_write();\n        resume;"),
    ("::pool_insert(_1: &mut Core", "::try_form_qc(copy _1, copy _2)", "::retry_fake(copy _1, copy _2)"),
    ("fn form_qc(", "    bb78: {", "    bb900: {\n        return;\n    }\n\n    bb78: {"),
    ("::verify_vote(_1: &Verifier", "        resume;", "        opaque_pool_write();\n        resume;"),
])
def test_unknown_cleanup_call_or_extra_block_is_unsupported(gate, sumeragi_reducer_mir, header, old, new):
    mutated = replace_in_item(sumeragi_reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported):
        gate.program(mutated)


def test_ambiguous_method_is_unsupported(gate, sumeragi_reducer_mir):
    item = gate.caller_item(sumeragi_reducer_mir, "pool_insert", gate.SIGNATURES["pool_insert"])
    with pytest.raises(gate.Unsupported, match="owner, name or signature"):
        gate.program(sumeragi_reducer_mir + "\n" + item + "\n")
