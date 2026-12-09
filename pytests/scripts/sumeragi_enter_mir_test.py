"""Differential and unsupported-MIR controls for height entry, keys, and restore."""

import importlib
import re
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    scripts = Path(__file__).resolve().parents[2] / "scripts/formal"
    monkeypatch.syspath_prepend(str(scripts))
    return importlib.import_module("sumeragi_enter_mir")


def change(mir, method, before, after):
    """Replace one explicit instruction inside one rustc item, including closures."""
    if method == "select_signer":
        owner = ""
    elif method.startswith(("resume_view", "timeout_view")):
        owner = r"safety::<impl at crates/iroha_sumeragi/src/safety\.rs:[^\n>]+>::"
    elif method.startswith("restore_round"):
        owner = r"restart::<impl at crates/iroha_sumeragi/src/machine/restart\.rs:[^\n>]+>::"
    else:
        owner = r"round::<impl at crates/iroha_sumeragi/src/machine/round\.rs:[^\n>]+>::"
    header = re.compile(
        "^fn " + owner + re.escape(method) + r"\(", re.M,
    )
    (start,) = header.finditer(mir)
    end = mir.index("\n}", start.end())
    body = mir[start.end():end]
    assert body.count(before) == 1, (method, before)
    return mir[:start.end()] + body.replace(before, after) + mir[end:]


def test_check_accepts_retained_program(gate, sumeragi_reducer_mir, monkeypatch):
    compiler = importlib.import_module("sumeragi_reducer_mir")
    monkeypatch.setattr(compiler, "compile_mir", lambda: sumeragi_reducer_mir)
    assert gate.main(["--check"]) in (None, 0)


def test_check_rejects_changed_entry_view(gate, sumeragi_reducer_mir, monkeypatch):
    """Even an understood changed instruction must invalidate the generated file."""
    mir = change(sumeragi_reducer_mir, "enter_height",
                 "((*_1).21: u64) = const 0_u64;", "((*_1).21: u64) = const 1_u64;")
    compiler = importlib.import_module("sumeragi_reducer_mir")
    monkeypatch.setattr(compiler, "compile_mir", lambda: mir)
    assert '.write "view" "1"' in gate.entry_functions(gate.Functions(mir))
    with pytest.raises(SystemExit) as stopped:
        gate.main(["--check"])
    assert stopped.value.code not in (None, 0)


@pytest.mark.parametrize(("method", "before", "after"), [
    pytest.param("enter_height", "((*_1).19: bool) = const false;",
                 "((*_1).19: bool) = const true;", id="await-even-after-entry"),
    pytest.param("enter_height", "Lt(move _15, move _16)", "Le(move _15, move _16)",
                 id="exclude-applied-predecessor"),
    pytest.param("enter_height", "0: bb67, otherwise: bb66", "0: bb66, otherwise: bb67",
                 id="invert-halt-after-restore-check"),
    pytest.param("select_keys", "signs: const true", "signs: const false",
                 id="disarm-selected-key"),
    pytest.param("select_keys::{closure#5}", "signs: const false", "signs: const true",
                 id="arm-observer"),
    pytest.param("select_keys::{closure#1}", "Not(move _9)", "copy _9",
                 id="invert-unanchored-status"),
    pytest.param("take_restore", "0: bb22, otherwise: bb17", "0: bb17, otherwise: bb22",
                 id="invert-consistency-check"),
    pytest.param("take_restore::{closure#0}", "Lt(move _3, move _4)", "Le(move _3, move _4)",
                 id="discard-due-record"),
    pytest.param("take_restore::{closure#1}::{closure#0}", "Eq(move _3, move _4)",
                 "Ne(move _3, move _4)", id="validate-wrong-height"),
    pytest.param("take_restore::{closure#2}", "Eq(move _3, move _4)", "Ne(move _3, move _4)",
                 id="consume-wrong-height"),
    pytest.param("select_signer", "Ge(copy _3, move _33)", "Gt(copy _3, move _33)",
                 id="exclusive-abstention-floor"),
    pytest.param("select_signer", "_0 = SignerChoice::Conflict;", "_0 = SignerChoice::Observer;",
                 id="suppress-conflict"),
    pytest.param("resume_view", "::max(move _3)", "::min(move _3)", id="resume-earliest-view"),
    pytest.param("resume_view::{closure#4}", "const 1_u64", "const 0_u64",
                 id="fail-to-advance-high-tc"),
    pytest.param("restore_round", "Gt(copy _31, move _42)", "Lt(copy _31, move _42)",
                 id="restore-view-comparison"),
    pytest.param("restore_round", "_35 = &(_2.10: std::option::Option<message::Qc>);",
                 "_35 = &(_2.4: std::option::Option<message::Qc>);", id="restore-parent-as-lock"),
    pytest.param("restore_round", "0: bb64, otherwise: bb63", "0: bb63, otherwise: bb64",
                 id="commit-after-height-change"),
])
def test_changed_controls_do_not_reproduce_program(gate, sumeragi_reducer_mir, method, before, after):
    mir = change(sumeragi_reducer_mir, method, before, after)
    # Only the owning emitter can change. The two CLI checks above cover the
    # complete file, including the production composition of these fragments.
    root = method.split("::")[0]
    try:
        if root == "select_signer":
            generated = gate.signer_program(mir)
        elif root == "resume_view":
            generated = gate.resume_view_program(mir)
        elif root == "restore_round":
            generated = gate.restore_round_program(mir)
        else:
            render = {"enter_height": gate.entry_functions, "select_keys": gate.key_select,
                      "take_restore": gate.restore_functions}[root]
            generated = render(gate.Functions(mir))
    except gate.Unsupported:
        return
    except (KeyError, IndexError, TypeError):
        # The public entry point turns an unknown symbolic operand into Unsupported.
        with pytest.raises(gate.Unsupported):
            gate.generate(mir)
        return
    assert generated.strip() not in gate.OUTPUT.read_text(encoding="utf-8")


@pytest.mark.parametrize(("method", "before", "after"), [
    pytest.param("enter_height", "_46 = round::<impl Core>::reset_view(",
                 "_46 = round::<impl Core>::unreviewed_write(", id="unknown-callee"),
    pytest.param("select_keys", "bb15: {", "bb15: {\n        unreviewed_effect;",
                 id="unrecognised-statement"),
    pytest.param("take_restore", "goto -> bb2;\n    }\n\n    bb2:",
                 "unreviewed -> bb2;\n    }\n\n    bb2:", id="unrecognised-terminator"),
    pytest.param("enter_height", "    bb68: {",
                 "    bb10000: {\n        unreviewed_effect;\n    }\n\n    bb68: {",
                 id="unvisited-normal-block"),
    pytest.param("select_keys", "    bb32 (cleanup): {",
                 "    bb32 (cleanup): {\n        unreviewed_effect;",
                 id="unrecognised-cleanup-instruction"),
])
def test_uninterpreted_mir_fails_closed(gate, sumeragi_reducer_mir, method, before, after):
    mir = change(sumeragi_reducer_mir, method, before, after)
    with pytest.raises(gate.Unsupported):
        gate.generate(mir)
