"""Control flow, owner resolution and drift tests for the direct Core transfer MIR.

Set FASTPQ_TEST_CORE_MIR to a full dump or the checked --extract selection.
The parser and control-flow fixture also run without a Core build.
"""

import importlib
import os
from pathlib import Path
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def dispatch():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("fastpq_transfer_dispatch_mir")


@pytest.fixture(scope="module")
def reviewed(dispatch):
    path = os.environ.get("FASTPQ_TEST_CORE_MIR")
    if not path:
        pytest.skip("set FASTPQ_TEST_CORE_MIR to the full or extracted iroha_core MIR")
    return dispatch.read(Path(path))


def test_normal_paths_and_cleanup(dispatch):
    body = """fn fixture(_1: bool) -> () {
    bb0: {
        _2 = allocate() -> [return: bb1, unwind: bb5];
    }

    bb1: {
        switchInt(copy _1) -> [0: bb2, otherwise: bb3];
    }

    bb2: {
        goto -> bb4;
    }

    bb3: {
        goto -> bb1;
    }

    bb4: {
        return;
    }

    bb5 (cleanup): {
        resume;
    }
}"""
    graph = dispatch.Function("fixture", body)
    assert graph.edges == {0: [1], 1: [2, 3], 2: [4], 3: [1], 4: []}
    graph.expect(0, "allocate()", "return: bb1")
    graph.order(0, 1, 2, 4)
    assert not graph.reaches(0, 5)
    assert graph.reaches(3, 4)
    assert not graph.reaches(1, 4, avoid=2)
    with pytest.raises(ValueError, match="must precede"):
        graph.order(3, 4)
    with pytest.raises(ValueError, match="expected"):
        graph.expect(0, "return: bb1", "allocate()")
    for bad in ["", body[:-1], body.replace("bb2:", "bb1:"),
                body.replace("goto -> bb4", "goto -> bb5"), body.replace("return;", "unknown;")]:
        with pytest.raises(ValueError):
            dispatch.Function("fixture", bad)


@pytest.mark.parametrize(("term", "targets"), [
    ("return;", []), ("unreachable;", []), ("goto -> bb3;", [3]),
    ("_1 = check() -> [return: bb4, unwind: bb7];", [4]),
    ("_0 = panic() -> unwind continue;", []),
    ("_0 = panic() -> bb7;", []),
    ('assert(copy _1, "bb1") -> [success: bb2, unwind: bb3];', [2]),
    ("switchInt(move _9) -> [0: bb4, 1: bb8, otherwise: bb3];", [4, 8, 3]),
])
def test_successors(dispatch, term, targets):
    assert dispatch.successors(term) == targets


def test_selection_roundtrip(dispatch, reviewed, tmp_path):
    data = dispatch.selection(reviewed)
    path = tmp_path / "core.mir"
    export = tmp_path / "dispatch.mir"
    path.write_bytes(b"fn unused() {\n    bb0: {\n        return;\n    }\n}\n\n" + data)
    assert dispatch.read(path) == reviewed
    assert dispatch.items(data) == reviewed
    proc = subprocess.run([sys.executable, "-B", dispatch.__file__, "--mir", path, "--extract", export],
                          check=True, text=True, capture_output=True)
    assert export.read_bytes() == data
    assert f"{len(reviewed)} Core MIR items" in proc.stdout
    alias = tmp_path / "alias.mir"
    alias.hardlink_to(path)
    failed = subprocess.run([sys.executable, "-B", dispatch.__file__, "--mir", path, "--extract", alias],
                            text=True, capture_output=True)
    assert failed.returncode and "do not replace input" in failed.stderr
    assert path.read_bytes().startswith(b"fn unused(")


def test_owner_integrity(dispatch, reviewed):
    data = dispatch.selection(reviewed)
    a = next(iter(reviewed.values())).encode()
    for malformed in (b"", data + a, data.replace(a, b""), data[:-2]):
        with pytest.raises(ValueError):
            dispatch.items(malformed)
    relocated = data.replace(b"<impl at crates/", b"<impl at /renamed checkout/crates/")
    relocated = relocated.replace(b"{closure@crates/", b"{closure@/renamed checkout/crates/")
    assert relocated != data and dispatch.items(relocated) == reviewed


def test_adapter_bodies(dispatch, reviewed):
    code = dispatch.adapter_blocks(reviewed)
    assert tuple(code) == dispatch.ADAPTERS
    for method in code:
        assert code[method][1] == ["return;"]
        assert code[method][0][-1].endswith(" -> [return: bb1, unwind continue];")
        for ops in code[method].values():
            for op in ops:
                assert "\n        " + op + "\n" in reviewed[method]
        bad = {**reviewed, method: reviewed[method].replace("unwind continue", "unwind unreachable")}
        with pytest.raises(ValueError):
            dispatch.adapter_blocks(bad)


def test_lean_comparison(dispatch, reviewed, tmp_path):
    blocks = dispatch.adapter_blocks(reviewed)
    code = "\n".join(op for method in dispatch.ADAPTERS for i in (0, 1) for op in blocks[method][i]) + "\n"
    assert len(code.splitlines()) == 8
    lean = tmp_path / "adapter.txt"
    lean.write_text(code)
    assert dispatch.compare_lean(reviewed, lean) == 8
    mir = tmp_path / "core.mir"
    mir.write_bytes(dispatch.selection(reviewed))
    extract = tmp_path / "selection.mir"
    cmd = [sys.executable, "-B", dispatch.__file__, "--mir", mir, "--lean", lean, "--extract", extract]
    lean.write_text(code.replace("move _5, move _6", "copy _5, move _6"))
    failed = subprocess.run(cmd, capture_output=True, text=True)
    assert failed.returncode and "Lean adapter instructions differ" in failed.stderr
    assert not extract.exists()
    for changed in (code.rstrip(), code + "\n", code.replace("return;\n", "", 1)):
        lean.write_text(changed)
        with pytest.raises(ValueError, match="Lean adapter instructions differ"):
            dispatch.compare_lean(reviewed, lean)
    lean.write_text(code)
    assert "Matched 8 Lean" in subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
    assert extract.read_bytes() == mir.read_bytes()


@pytest.fixture(scope="module")
def graph(dispatch, reviewed):
    functions = {key: dispatch.Function(key, item) for key, item in reviewed.items()}
    dispatch.route(functions)
    assert dispatch.check(reviewed) == sum(len(item.nodes) for item in functions.values())
    return functions


@pytest.mark.parametrize(("method", "original", "changed"), [
    ("external", "copy _6, const true)", "copy _6, const false)"),
    ("signed", "validate_transaction_with_runtime_executor(copy _55", "validate_transaction_with_runtime_executor(copy _56"),
    ("validate", "copy _2, copy _4, copy _1, copy _3)", "copy _2, copy _3, copy _1, copy _3)"),
    ("body", "[0: bb46, otherwise: bb44]", "[0: bb44, otherwise: bb46]"),
    ("candidate", "InstructionBox::as_opaque", "InstructionBox::as_any"),
    ("carrier", "0: bb9, otherwise: bb5", "0: bb8, otherwise: bb5"),
    ("body", "_483 = std::option::Option::<attachment_custody::AttachmentCustody<'_>>::None",
     "_483 = std::option::Option::<attachment_custody::AttachmentCustody<'_>>::Some(copy _490)"),
    ("native_action", "[0: bb2, otherwise: bb1]", "[0: bb1, otherwise: bb2]"),
    ("meter", "authority: copy _3, isi: copy _83", "authority: copy _3, isi: copy _84"),
    ("choose", "switchInt(move _3) -> [0: bb4", "switchInt(move _3) -> [0: bb2"),
    ("origin", "_11 = &mut ((*_34).166:", "_11 = &mut ((*_33).166:"),
    ("origin", "set_lifecycle_origin(move _11, copy _2)", "set_lifecycle_origin(move _11, copy _6)"),
    ("origin", "run: move _3, self: copy _1", "run: move _3, self: copy _2"),
    ("origin", "set_lifecycle_origin(move _16, copy _6)", "set_lifecycle_origin(move _16, copy _2)"),
    ("origin", "_0 = move _18;", "_0 = move _19;"),
    ("origin", "lifecycle execution scope unwound", "lifecycle scope unwound"),
    ("origin", "_23 = move _19;", "_23 = move _18;"),
    ("origin", "_28 = const true;", "_28 = const false;"),
    ("origin_run", "unwind continue", "unwind unreachable"),
    ("execute_instruction", "move _5, move _6)", "copy _5, move _6)"),
    ("execute_instruction_with_profile_and_contract_runtime_context",
     "Option::<SignedSwapDebit>::None", "Option::<SignedSwapDebit>::Some(move _9)"),
    ("policy", "swap_debit: move _8", "swap_debit: move _7"),
    ("native", "authority: copy _5", "authority: copy _4"),
    ("registry", "_50 = move _4", "_50 = move _3"),
    ("within", "_4 = copy (*_11)", "_4 = copy (*_10)"),
    ("executor", "[0: bb78, 1: bb77", "[0: bb77, 1: bb78"),
    ("initial", "_398 = copy _2;", "_398 = copy _406;"),
    ("initial", "[0: bb303, otherwise: bb300]", "[0: bb300, otherwise: bb303]"),
    ("initial", "[0: bb308, otherwise: bb310]", "[0: bb310, otherwise: bb308]"),
    ("initial", "::from_residual(copy _412) -> [return: bb380", "::from_residual(copy _412) -> [return: bb310"),
    ("initial", "_420 = copy _398;", "_420 = copy _406;"),
    ("swap", "authorizes(copy _2, copy _4", "authorizes(copy _2, copy _6"),
    ("authorizes", "[0: bb15, otherwise: bb2]", "[0: bb2, otherwise: bb15]"),
    ("permission", "::eq(move _7, move _10)", "::eq(move _7, move _7)"),
    ("permission", "asset_definition: move _25", "asset_definition: move _26"),
    ("grant", "account_roles_iter(copy _1, copy _2)", "account_roles_iter(copy _1, copy _1)"),
    ("direct", "account_contains_inherent_permission", "account_contains_permission"),
    ("authorized", "[0: bb30, 1: bb22", "[0: bb22, 1: bb30"),
    ("handler", "_0 = copy _2(copy _3, copy _4, copy _5)", "_0 = copy _2(copy _3, copy _5, copy _4)"),
    ("table", "(move _238, move _239)", "(move _235, move _239)"),
    ("numeric", "copy _2, move _4, move _5, move _6)", "copy _2, move _5, move _4, move _6)"),
    ("auth", "transcript_authority: move _5", "transcript_authority: move _4"),
    ("authority_policy", "[0: bb17, 1: bb10", "[0: bb10, 1: bb17"),
    ("source", "[0: bb21, otherwise: bb20]", "[0: bb20, otherwise: bb21]"),
    ("capture", "copy _2, copy _20, copy _10, move _21, move _26)",
     "copy _2, copy _10, copy _20, move _21, move _26)"),
    ("in_place", "copy _32, copy _33, copy _34, copy _35", "copy _33, copy _32, copy _34, copy _35"),
])
def test_route_drift_before_fingerprinting(dispatch, reviewed, graph, method, original, changed):
    # The selected checks must reject these changes even without whole-item digests.
    source = reviewed[method]
    assert source.count(original) == 1
    altered = dispatch.Function(method, source.replace(original, changed))
    with pytest.raises(ValueError):
        dispatch.route({**graph, method: altered})


def test_unreviewed_drift_outside_selected_operands(dispatch, reviewed, graph):
    source = reviewed["initial"]
    changed = source.replace("debug debit_authority => _398;", "debug debit_authority => _406;")
    assert changed != source
    dispatch.route({**graph, "initial": dispatch.Function("initial", changed)})
    with pytest.raises(ValueError, match="unreviewed MIR in initial"):
        dispatch.check({**reviewed, "initial": changed})


def test_initial_gate_edges(dispatch, reviewed, tmp_path):
    expected = b"""295 296 355
296 297,310 -
297 298,310,28 -
298 299 329
299 303,300 -
300 301 329
301 302 329
302 310 -
303 304 329
304 305 329
305 306,307,28 -
306 308,310 -
307 380 329
308 309 329
309 316 -
310 311 329
311 312 329
312 313 329
"""
    assert dispatch.initial_edges(reviewed) == expected
    gate = tmp_path / "gate.txt"
    gate.write_bytes(expected)
    mir = tmp_path / "core.mir"
    mir.write_bytes(dispatch.selection(reviewed))
    cmd = [sys.executable, "-B", dispatch.__file__, "--mir", mir, "--gate", gate]
    assert "Matched 18 Lean Initial" in subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
    for changed in (expected.replace(b"295 296 355", b"295 296 329"),
                    expected.replace(b"299 303,300", b"299 300,303"), expected.rstrip()):
        gate.write_bytes(changed)
        failed = subprocess.run(cmd, capture_output=True, text=True)
        assert failed.returncode and "Lean Initial gate edges differ" in failed.stderr


def test_scope_edges(dispatch, reviewed, tmp_path):
    expected = b"""0 25 -
1 2,3,7 -
2 24 -
3 30 21
4 5 21
5 23 -
6 9,8,7 -
7 - -
8 22 -
9 11 -
10 - 14
11 - -
12 - -
13 19 -
14 19,13 -
15 21,16 -
16 21 -
17 21,18 -
18 21 -
19 15,17 -
20 12 -
21 12,20 -
22 29 -
23 28 -
24 27 -
25 26 -
26 1 21
27 4 21
28 6 19
29 10 14
30 11 -
"""
    assert dispatch.scope_edges(reviewed) == expected
    mir = tmp_path / "core.mir"
    mir.write_bytes(dispatch.selection(reviewed))
    scope = tmp_path / "scope.txt"
    scope.write_bytes(expected)
    cmd = [sys.executable, "-B", dispatch.__file__, "--mir", mir, "--scope", scope]
    assert "Matched 31 Lean lifecycle scope" in subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
    failed = subprocess.run([*cmd, "--extract", scope], capture_output=True, text=True)
    assert failed.returncode and "do not replace input" in failed.stderr
    assert scope.read_bytes() == expected
    extract = tmp_path / "extract.mir"
    for changed in (expected.replace(b"10 - 14", b"10 14 -"), expected.replace(b"28 6 19", b"28 6 21"),
                    expected.replace(b"19 15,17", b"19 17,15"), expected.rstrip()):
        scope.write_bytes(changed)
        failed = subprocess.run([*cmd, "--extract", extract], capture_output=True, text=True)
        assert failed.returncode and "Lean lifecycle scope edges differ" in failed.stderr
        assert not extract.exists()


@pytest.mark.parametrize(("original", "changed"), [
    ("bb12 (cleanup):", "bb12:"),
    ("resume_unwind(copy _23) -> bb14;", "resume_unwind(copy _23) -> bb11;"),
    ("drop(_19) -> [return: bb19,", "drop(_19) -> [return: bb11,"),
    ("drop(_3) ->", "drop(_19) ->"),
    ("switchInt(copy _28)", "switchInt(copy _31)"),
    ("_32 = discriminant(_12);", "_32 = discriminant(_19);"),
    ("[return: bb6, unwind: bb19]", "[return: bb6, unwind continue]"),
    ("resume;", "unreachable;"),
])
def test_scope_rejects_cleanup_drift(dispatch, reviewed, original, changed):
    source = reviewed["origin"]
    assert source.count(original) == 1
    with pytest.raises(ValueError):
        dispatch.scope_edges({**reviewed, "origin": source.replace(original, changed)})
