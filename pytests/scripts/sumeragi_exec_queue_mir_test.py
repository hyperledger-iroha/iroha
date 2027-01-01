"""Check the ExecSched/collect/commit-stage translator against mutations of a driver MIR slice.

The MIR-dependent tests read the driver slice named by the environment variable
``SUMERAGI_DRIVER_MIR`` (as written by ``sumeragi_exec_queue_mir.py --slice``).
Local runs skip those controls only when the variable is unset. The formal
workflow supplies the checked driver slice. No test compiles Rust.
"""

import importlib
import os
import re
from dataclasses import replace
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


def test_formal_workflow_supplies_the_checked_driver_slice():
    """Run the mutation controls on the same Core emission as the program check."""
    workflow = (ROOT / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    job = workflow.split("\n  lean:\n", 1)[1].split("\n  conformance:\n", 1)[0]
    commands = [line.strip() for line in job.splitlines()]
    translator = "python3 -B scripts/formal/sumeragi_exec_queue_mir.py"
    core = '"$RUNNER_TEMP/iroha_core.mir"'
    driver = '"$RUNNER_TEMP/sumeragi-driver.mir"'
    (tests,) = (line for line in commands if "pytests/scripts/sumeragi_*_mir_test.py" in line)
    assert tests.startswith(f"SUMERAGI_DRIVER_MIR={driver} python3 -B -m pytest ")
    assert (
        commands.index(f"python3 -B scripts/formal/sumeragi_reducer_mir.py --emit iroha_core {core}")
        < commands.index(f"{translator} --check --mir-core {core}")
        < commands.index(f"{translator} --mir-core {core} --slice {driver}")
        < commands.index(tests)
    )


@pytest.mark.parametrize("empty", [False, True], ids=["missing", "empty"])
def test_explicit_driver_slice_cannot_be_missing_or_empty(monkeypatch, tmp_path, empty):
    path = tmp_path / "driver.mir"
    monkeypatch.setenv("SUMERAGI_DRIVER_MIR", str(path))
    if empty:
        path.touch()
    try:
        with pytest.raises(pytest.fail.Exception, match="SUMERAGI_DRIVER_MIR"):
            driver_mir_path()
    except pytest.skip.Exception as error:
        pytest.fail(f"explicit driver slice was skipped: {error}")


def load_gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        return importlib.import_module("sumeragi_exec_queue_mir")


def driver_mir_path() -> Path:
    value = os.environ.get("SUMERAGI_DRIVER_MIR")
    if value is None:
        pytest.skip("SUMERAGI_DRIVER_MIR is not set")
    path = Path(value)
    if not path.is_file() or not path.stat().st_size:
        pytest.fail(f"SUMERAGI_DRIVER_MIR={path} must be a nonempty file")
    return path


@pytest.fixture(scope="module")
def production():
    path = driver_mir_path()
    return load_gate(), path.read_text(encoding="utf-8")


@pytest.fixture(scope="module")
def gate():
    return load_gate()


def body(mir: str, name: str, receiver: str) -> str:
    """The text of one driver method body in the slice."""
    found = re.search(r"\nfn [^\n]*::" + re.escape(name) + r"\(_1: " + re.escape(receiver) + r"[,)]", mir)
    assert found, name
    start = found.start() + 1
    return mir[start:mir.index("\n}\n", start) + 3]


def mutate(mir: str, name: str, receiver: str, pattern: str, replacement: str) -> str:
    item = body(mir, name, receiver)
    changed, count = re.subn(pattern, replacement, item, count=1)
    assert count == 1, (name, pattern)
    return mir.replace(item, changed)


def replace_once(mir: str, old: str, new: str) -> str:
    assert old in mir, old
    return mir.replace(old, new, 1)


EXEC = "&mut ExecSched"
KERNEL = "&mut driver::Kernel"
COMMITS = r"VecDeque::<std::sync::Arc<exec::Commit>>::"
# the first call of a driver body that no exec or Kernel analysis reads
WAKE_CALL = "_1 = std::sync::OnceLock::<Thread>::new() -> [return: bb1, unwind continue];"


def test_scheduler_constructor_follows_done_and_checks_the_whole_signature(gate):
    owner = "exec::<impl at crates/iroha_core/src/sumeragi/driver/exec.rs:901:1: 901:15>"
    done = gate.Fn(owner + "::done", [(1, EXEC), (2, "u64"), (3, "ExecDone")],
                   "std::option::Option<u64>", {}, {})
    new = gate.Fn(owner + "::new", [(1, "u64"), (2, "Backoff"), (3, "ExecutionRegistrations")],
                  "ExecSched", {}, {})
    foreign = replace(new, name=new.name.replace("901:", "902:"))
    assert gate.scheduler_constructor([foreign, done, new], done) is new
    for candidates in (
        [foreign], [new, new], [replace(new, ret="RetryGate")],
        [replace(new, params=new.params[:2])],
        [replace(new, params=[(1, "u64"), (2, "Backoff"), (3, "OtherRegistrations")])],
    ):
        with pytest.raises(gate.Unsupported, match="ExecSched::new"):
            gate.scheduler_constructor(candidates, done)


def test_publication_debug_span_follows_the_reviewed_derive(gate, monkeypatch, tmp_path):
    path = gate.DRIVER_DIR + "traits.rs"
    source = tmp_path / path
    source.parent.mkdir(parents=True)
    monkeypatch.setattr(gate, "ROOT", tmp_path)
    header = "#[derive(Debug, thiserror::Error)]\npub enum PublicationError {\n}\n"
    source.write_text("// Earlier documentation\n" + header, encoding="utf-8")
    assert gate.publication_debug_span() == f"{path}:2:10: 2:15"
    for changed in (header + header, header.replace("Debug, ", ""), header.replace("PublicationError", "Other")):
        source.write_text(changed, encoding="utf-8")
        with pytest.raises(gate.Unsupported, match="expected one reviewed PublicationError derive"):
            gate.publication_debug_span()


def test_publication_debug_span_must_match_the_emitted_formatter(production):
    gate, mir = production
    span = gate.publication_debug_span()
    changed = replace_once(mir, span + ">::fmt(_1: &driver::traits::PublicationError",
                           span + "0>::fmt(_1: &driver::traits::PublicationError")
    with pytest.raises(gate.Unsupported, match="Debug impl of driver::traits::PublicationError: 0 candidates"):
        gate.generate_all(changed)


def test_generated_programs_are_current(production):
    gate, mir = production
    program, collect = gate.generate_all(mir)
    assert program == gate.OUTPUT.read_text(encoding="utf-8")
    assert collect == gate.COLLECT_OUTPUT.read_text(encoding="utf-8")
    assert gate.generate(mir) == program
    outputs = gate.generate_outputs(mir)
    assert set(outputs) == {gate.OUTPUT, gate.COLLECT_OUTPUT, gate.STAGE_OUTPUT}
    assert outputs[gate.STAGE_OUTPUT] == gate.STAGE_OUTPUT.read_text(encoding="utf-8")


def test_check_mode_passes(production, capsys):
    gate, _ = production
    assert gate.main(["--mir", str(driver_mir_path()), "--check"]) == 0
    out = capsys.readouterr().out
    assert "match the MIR" in out and "CompiledCommitStageProgram.lean" in out


@pytest.mark.parametrize(("name", "receiver", "pattern", "replacement"), [
    # a second construction of BlockApplied anywhere in the driver
    ("require_recovery", EXEC, r"(\n        )(_\d+ = std::vec::Vec::<iroha_sumeragi::api::Event>::push\()",
     r"\1_0 = BlockApplied { height: copy _2, block_hash: const 0_usize, header: const 0_usize, "
     r"config: const 0_usize };\1\2"),
    # the notice's height is not the popped job's height
    ("done", EXEC, r"BlockApplied \{ height: copy _\d+,", "BlockApplied { height: const 0_u64,"),
    # the notice's block hash is not the job certificate's hash
    ("done", EXEC, r"BlockApplied \{ height: copy (_\d+), block_hash: move _\d+,",
     r"BlockApplied { height: copy \1, block_hash: copy \1,"),
    # the published job is not the front job
    ("done", EXEC, COMMITS + r"pop_front\(", COMMITS + "pop_back("),
    # the Ok guard of Committed no longer separates the publication
    ("done", EXEC, r"switchInt\(move (_\d+)\) -> \[0: (bb182), 1: (bb177), otherwise: bb3\];",
     r"switchInt(move \1) -> [0: \3, 1: \2, otherwise: bb3];"),
    # an unparsed statement on the publication path
    ("done", EXEC, r"(\n        )(_\d+ = std::collections::" + COMMITS + r"pop_front)", r"\1_0 = ?weird;\1\2"),
    # commit enqueues at the front
    ("commit", EXEC, COMMITS + r"push_back\(", COMMITS + "push_front("),
    # another method removes commit jobs
    ("commit_step", EXEC, r"(_\d+) = &(\(\(\*_1\)\.7: [^;]*;\n        _\d+ = std::collections::" + COMMITS + r")front\(",
     r"\1 = &mut \2pop_front("),
    # another method writes the applied watermark
    ("commit_step", EXEC, r"(\n        )(_\d+ = &\(\(\*_1\)\.7: )", r"\1((*_1).32: u64) = const 0_u64;\1\2"),
    # another method discards events
    ("answer", EXEC, r"std::vec::Vec::<iroha_sumeragi::api::Event>::push\(move (_\d+), move _\d+\)",
     r"std::vec::Vec::<iroha_sumeragi::api::Event>::clear(move \1)"),
    # collect reorders local
    ("collect", KERNEL, r"VecDeque::<iroha_sumeragi::api::Event>::push_back\(",
     "VecDeque::<iroha_sumeragi::api::Event>::push_front("),
])
def test_wrong_operations_are_rejected(production, name, receiver, pattern, replacement):
    gate, mir = production
    with pytest.raises(gate.Unsupported):
        gate.generate_all(mutate(mir, name, receiver, pattern, replacement))


def test_take_events_must_drain_the_event_field(production):
    gate, mir = production
    # Scheduling hints can move both fields. Target the actual emitted projections.
    fields = gate.aggregate_layout(gate.functions(mir), "ExecSched")
    events = fields.index("events")
    other = fields.index("arrived_during_build")
    changed = mutate(mir, "take_events", EXEC, rf"\(\*_1\)\.{events}:", f"(*_1).{other}:")
    with pytest.raises(gate.Unsupported, match="events writers"):
        gate.generate_all(changed)


@pytest.mark.parametrize(("name", "receiver", "pattern", "replacement", "message"), [
    # another method writes the stage cursor
    ("answer", EXEC, r"(\n        )(_\d+ = std::vec::Vec::<iroha_sumeragi::api::Event>::push\()",
     r"\1((*_1).9: bool) = const false;\1\2", "stage writers"),
    # another method constructs a commit-stage operation
    ("answer", EXEC, r"(\n        )(_\d+ = std::vec::Vec::<iroha_sumeragi::api::Event>::push\()",
     r"\1_9 = exec::Running::Commit;\1\2", "constructed in"),
    # next reaches commit_step while halted
    ("next", EXEC, r"switchInt\(move _3\) -> \[0: bb2, otherwise: bb4\];",
     "switchInt(move _3) -> [0: bb4, otherwise: bb2];", "guard"),
])
def test_wrong_stage_operations_are_rejected(production, name, receiver, pattern, replacement, message):
    gate, mir = production
    with pytest.raises(gate.Unsupported, match=message):
        gate.generate_outputs(mutate(mir, name, receiver, pattern, replacement))


@pytest.mark.parametrize(("call", "message"), [
    # a production caller of Kernel::deliver
    ("_1 = driver::Kernel::deliver(move _9, move _8) -> [return: bb1, unwind continue];", "Kernel::deliver"),
    # commit_step called outside next
    ("_1 = ExecSched::commit_step(move _9) -> [return: bb1, unwind continue];", "commit_step called from"),
    # the running slot taken outside done
    ("_1 = std::option::Option::<exec::Running>::take(move _9) -> [return: bb1, unwind continue];",
     "running moved out"),
])
def test_stage_entry_points_are_checked(production, call, message):
    gate, mir = production
    with pytest.raises(gate.Unsupported, match=message):
        gate.generate_outputs(replace_once(mir, WAKE_CALL, call))


def test_watermark_from_another_value_changes_the_program(production):
    gate, mir = production
    changed = mutate(mir, "done", EXEC, r"\(\(\*_1\)\.32: u64\) = copy _\d+;", "((*_1).32: u64) = copy _2;")
    program, _ = gate.generate_all(changed)
    assert "applied := now," in program
    assert program != gate.OUTPUT.read_text(encoding="utf-8")


def test_routing_notices_changes_the_collect_program(production):
    gate, mir = production
    changed = mutate(mir, "collect", KERNEL, r"-> \[13: (bb\d+), otherwise: (bb\d+)\]", r"-> [12: \1, otherwise: \2]")
    _, collect = gate.generate_all(changed)
    assert collect != gate.COLLECT_OUTPUT.read_text(encoding="utf-8")
    assert "| .recovery _ => collectLoop o rest2 { exec := k.exec," in collect


def test_mismatched_prepare_answer_changes_the_stage_program(production):
    gate, mir = production
    changed = mutate(mir, "done", EXEC, r"\(\(\*_1\)\.8: sumeragi::driver::exec::Stage\) = move (_\d+);",
                     r"((*_1).8: sumeragi::driver::exec::Stage) = move \1;\n        ((*_1).9: bool) = const true;")
    assert gate.generate_outputs(changed)[gate.STAGE_OUTPUT] != gate.STAGE_OUTPUT.read_text(encoding="utf-8")


# ---------------------------------------------------------------- slicing and modes


def mir_fn(header: str) -> str:
    return f"{header} {{\n    let mut _0: ();\n\n    bb0: {{\n        return;\n    }}\n}}\n"


DRIVER = "crates/iroha_core/src/sumeragi/driver/"
FOREIGN_BEFORE = mir_fn("fn block::<impl at crates/iroha_core/src/block.rs:1:1: 1:2>::a(_1: u8) -> ()")
FREE_BEFORE = mir_fn("fn sumeragi::status(_1: u8) -> ()")
DRIVER_B = mir_fn(f"fn driver::<impl at {DRIVER}mod.rs:1:1: 1:2>::b(_1: u8) -> ()")
DRIVER_FREE = mir_fn("fn driver::helper(_1: u8) -> ()")
DRIVER_C = mir_fn(f"fn exec::<impl at {DRIVER}exec.rs:1:1: 1:2>::c(_1: u8) -> ()")
FREE_AFTER = mir_fn("fn sumeragi::after(_1: u8) -> ()")
FOREIGN_AFTER = mir_fn("fn queue::<impl at crates/iroha_core/src/queue.rs:1:1: 1:2>::d(_1: u8) -> ()")


def names(gate, mir: str) -> list[str]:
    return [f.name for f in gate.functions(mir)]


def test_slice_is_the_run_from_first_to_last_driver_body(gate):
    core = "\n".join([FOREIGN_BEFORE, FREE_BEFORE, DRIVER_B, DRIVER_FREE, DRIVER_C, FREE_AFTER, FOREIGN_AFTER])
    sliced = gate.slice_driver(core)
    assert names(gate, sliced) == names(gate, DRIVER_B + DRIVER_FREE + DRIVER_C)
    first = core.split("\n").index(DRIVER_B.split("\n")[0]) + 1
    assert sliced.startswith(f"// iroha_core.mir line {first}\nfn driver::")
    # slicing a slice is the identity on its bodies
    assert names(gate, gate.slice_driver(sliced)) == names(gate, sliced)


def test_slice_refuses_a_foreign_body_inside_the_run(gate):
    core = "\n".join([DRIVER_B, FOREIGN_AFTER, DRIVER_C])
    with pytest.raises(gate.Unsupported, match="queue.rs"):
        gate.slice_driver(core)


def test_slice_refuses_missing_or_unterminated_driver_bodies(gate):
    with pytest.raises(gate.Unsupported, match="no body"):
        gate.slice_driver(FOREIGN_BEFORE + FOREIGN_AFTER)
    with pytest.raises(gate.Unsupported, match="unterminated"):
        gate.slice_driver(DRIVER_B + DRIVER_C[:-2])


def test_deliver_check_ignores_driver_tests(gate):
    call = "        _0 = driver::Kernel::deliver(move _1) -> [return: bb1, unwind continue];\n"
    def caller(header: str) -> str:
        return f"{header} {{\n    let mut _0: ();\n\n    bb0: {{\n{call}    }}\n\n    bb1: {{\n        return;\n    }}\n}}\n"
    tests = caller(f"fn tests::<impl at {DRIVER}tests/kernel.rs:1:1: 1:2>::t(_1: u8) -> ()")
    assert gate.deliver_callers(gate.functions(tests)).startswith("Kernel::deliver: no caller")
    production = caller(f"fn driver::<impl at {DRIVER}mod.rs:1:1: 1:2>::p(_1: u8) -> ()")
    with pytest.raises(gate.Unsupported, match="Kernel::deliver called from"):
        gate.deliver_callers(gate.functions(production))


def test_mir_core_slices_a_whole_crate_mir(production, tmp_path, capsys):
    gate, mir = production
    # the driver bodies of the slice, between bodies of other files
    driver = [f"fn {chunk}" for chunk in re.split(r"(?m)^fn ", mir)[1:]]
    driver = [text[:text.index("\n}\n") + 3] for text in driver]
    driver = [text for text in driver
              if not re.search(r"crates/iroha_core/src/(?!sumeragi/driver/)[\w/]+\.rs", text.split("\n")[0])]
    core = tmp_path / "iroha_core.mir"
    core.write_text("\n".join([FOREIGN_BEFORE, *driver, FOREIGN_AFTER]), encoding="utf-8")
    assert gate.main(["--mir-core", str(core), "--check"]) == 0
    assert "match the MIR" in capsys.readouterr().out
    out = tmp_path / "driver.mir"
    assert gate.main(["--mir-core", str(core), "--slice", str(out)]) == 0
    located = [i for i, text in enumerate(driver) if DRIVER in text.split("\n")[0]]
    run = driver[located[0]:located[-1] + 1]
    assert names(gate, out.read_text(encoding="utf-8")) == [f.name for f in gate.functions("\n".join(run))]


def test_check_without_mir_compiles_fresh(production, monkeypatch, capsys):
    gate, mir = production
    calls = []
    monkeypatch.setattr(gate, "compile_driver_mir", lambda: calls.append(1) or mir)
    assert gate.main(["--check"]) == 0
    assert calls == [1]
    assert "match the MIR" in capsys.readouterr().out


def test_fresh_compile_slices_the_compiled_crate(gate, monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    reducer = importlib.import_module("sumeragi_reducer_mir")
    seen = []

    def fake(package, output):
        seen.append(package)
        Path(output).write_text("\n".join([FOREIGN_BEFORE, DRIVER_B, DRIVER_FREE, DRIVER_C, FOREIGN_AFTER]),
                                encoding="utf-8")

    monkeypatch.setattr(reducer, "compile_library", fake)
    sliced = gate.compile_driver_mir()
    assert seen == ["iroha_core"]
    assert names(gate, sliced) == names(gate, DRIVER_B + DRIVER_FREE + DRIVER_C)


@pytest.mark.parametrize("argv", [
    ["--write"],
    ["--print"],
    ["--mir-core", "x", "--mir", "y", "--check"],
    ["--mir", "x", "--slice", "y"],
])
def test_bad_arguments_are_refused(gate, argv):
    with pytest.raises(SystemExit):
        gate.main(argv)
