"""Control-flow and mutation checks for the q77 normal-return projection."""

import importlib
import os
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def mir(monkeypatch):
    """Resolve the same compiler helpers used by the command."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_verifier_mir")


def test_item(mir):
    source = """fn return_value(_1: usize) -> usize {
    bb0: {
        _0 = copy _1;
        return;
    }

    bb1 (cleanup): {
        resume;
    }
}"""
    owner = r"return_value\(_1: usize\) -> usize"
    body = mir.item(source + "\n", owner)
    assert mir.instructions(body).splitlines() == [source.splitlines()[0], "bb0", "_0 = copy _1;", "return;"]
    for broken in ["", source + "\n" + source, source[:-1]]:
        with pytest.raises(mir.Unsupported):
            mir.item(broken, owner)


def test_control_flow(mir):
    graph = {
        "bb0": ["goto -> bb1;"],
        "bb1": ["switchInt(move _4) -> [0: bb2, otherwise: bb3];"],
        "bb2": ["_1 = f() -> [return: bb1, unwind: bb4];"],
        "bb3": ["return;"],
    }
    assert mir.normal_edges(graph["bb2"]) == ["bb1"]
    assert mir.on_path(graph, "bb2", "bb3")
    assert not mir.on_path(graph, "bb0", "bb4")
    assert mir.calls(graph, "goto", "switchInt", "^return;") == ["bb0", "bb1", "bb3"]
    for pattern in ["missing", "bb"]:
        with pytest.raises(mir.Unsupported):
            mir.unique(graph, pattern)
    for path in [["bb2", "bb3"], ["bb3", "bb2"], ["bb2", "bb2"]]:
        with pytest.raises(mir.Unsupported):
            mir.require_order(graph, path)
    for term in ["resume;", "goto -> exit;"]:
        with pytest.raises(mir.Unsupported):
            mir.normal_edges([term])


def checks(names):
    """Branching Result calls with independent success and residual paths."""
    graph = {}
    for i, name in enumerate(names):
        n = 4*i
        graph[f"bb{n}"] = [f"_1 = {name}() -> [return: bb{n+1}, unwind continue];"]
        graph[f"bb{n+1}"] = [f"_2 = <Result<(), E> as Try>::branch(move _1) -> [return: bb{n+2}, unwind continue];"]
        graph[f"bb{n+2}"] = [
            "_3 = discriminant(_2);",
            f"switchInt(move _3) -> [0: bb{n+4}, 1: bb{n+3}, otherwise: bb99];",
        ]
        graph[f"bb{n+3}"] = ["_0 = <Result<(), E> as FromResidual<F>>::from_residual(move _4) -> [return: bb98, unwind continue];"]
    graph[f"bb{4*len(names)}"] = ["_0 = Result::<(), E>::Ok(const ());", "goto -> bb98;"]
    graph["bb98"] = ["return;"]
    graph["bb99"] = ["unreachable;"]
    return graph


def test_lean_projection(mir):
    graph = dict(reversed(list(checks(mir.CHECKS).items())))
    fields = mir.post_checks(graph, "bb20")
    assert fields == ["plans", "geometry", "ood", "authenticate", "chains"]
    graph["bb20"][-1] = "return;"
    code = mir.flow(graph, "bb0", {
        mir.result_switch(graph, f"bb{4*i}"): "c." + field for i, field in enumerate(fields)
    })
    assert "  | 2 => .test c.plans 4 3" in code
    assert "  | 20 => .done true" in code
    assert code.count(".done false") == 5
    assert code.count(".test ") == 5
    assert "99 =>" not in code
    shuffled = mir.post_checks(checks(list(mir.CHECKS)[::-1]), "bb20")
    assert shuffled != fields
    with pytest.raises(mir.Unsupported):
        mir.flow(graph, "bb0", {})
    with pytest.raises(mir.Unsupported):
        mir.flow(graph, "bb20", {"bb2": "c.plans"})


def test_lean_region(mir):
    projection = mir.project("  | 0 => .done true", "  | 1 => .done false", 1, 77, 8388608, 500084)
    source = "-- Begin projected MIR.\n" + projection + "-- End projected MIR.\n"
    mir.compare(projection, source)
    for old, new in [("d.rowRoot", "r.context"), ("77", "76"), ("500084", "500085"), ("8388608", "8388609"),
                     ("done false", "done true"), ("40 1", "40 2")]:
        with pytest.raises(mir.Unsupported):
            mir.compare(projection, source.replace(old, new))
    with pytest.raises(mir.Unsupported):
        mir.compare(projection, source + source)


@pytest.mark.parametrize("i", range(5))
@pytest.mark.parametrize("mutation", ["use_error", "skip", "no_rejection", "unexpected_variant", "unrelated_result", "wrong_tag"])
def test_each_decision_branch(mir, i, mutation):
    graph = checks(mir.CHECKS)
    n = 4*i
    if mutation == "use_error":
        graph[f"bb{n+2}"][-1] = f"switchInt(move _3) -> [0: bb{n+3}, 1: bb{n+4}, otherwise: bb99];"
    elif mutation == "skip":
        graph[f"bb{n}"] = [graph[f"bb{n}"][0].replace(f"bb{n+1}", f"bb{n+4}")]
    elif mutation == "no_rejection":
        graph[f"bb{n+3}"] = ["goto -> bb98;"]
    elif mutation == "unrelated_result":
        graph[f"bb{n+1}"][0] = graph[f"bb{n+1}"][0].replace("move _1", "move _5")
    elif mutation == "wrong_tag":
        graph[f"bb{n+2}"][0] = "_3 = discriminant(_7);"
    else:
        graph["bb99"] = ["return;"]
    with pytest.raises(mir.Unsupported):
        mir.post_checks(graph, "bb20")


def test_pinned_compilation(mir, tmp_path, monkeypatch):
    emitted = []
    monkeypatch.setattr(mir.subprocess, "run", lambda command, **kwargs: emitted.append((command, kwargs)))
    path = tmp_path / "verification.mir"
    mir.emit(path)
    command, options = emitted.pop()
    assert command[-1] == "--emit=mir=" + str(path)
    assert "dev" in command
    assert "fastpq_prover" in command and "--lib" in command and "--locked" in command
    assert "-Copt-level=0" in command and "-Cdebug-assertions=yes" in command
    assert options["check"] and options["env"]["CARGO_ENCODED_RUSTFLAGS"] == ""
    mir.emit(tmp_path / "norito.mir", codec=True)
    command, _ = emitted.pop()
    assert "norito" in command and "base-codec,json,simd-accel" in command


def test_owner_index(mir):
    source = """fn bind(_1: usize) -> usize {
    bb0: {
        _0 = copy _1;
        return;
    }
}"""
    owner = mir.owners(source, {"binding": "bind"})["binding"]
    assert mir.digest(owner) != mir.digest(owner.replace("copy _1", "copy _2"))
    for invalid in [source[:-1], source + "\n" + source, source.replace("bind", "other")]:
        with pytest.raises(mir.Unsupported):
            mir.owners(invalid, {"binding": "bind"})


def test_reuse_cli(mir, tmp_path, monkeypatch):
    """Reading stored MIR does not invoke the compiler again."""
    emitted = []
    checked = []

    def write(path, *, codec=False):
        emitted.append(path.name)
        path.write_text("codec" if codec else "prover")

    monkeypatch.setattr(mir, "emit", write)
    monkeypatch.setattr(mir, "check", lambda p, c: checked.append((p, c)))
    monkeypatch.setattr(sys, "argv", ["mir", "--emit", str(tmp_path)])
    mir.main()
    assert not checked
    monkeypatch.setattr(sys, "argv", ["mir", "--check", "--mir", str(tmp_path)])
    mir.main()
    assert emitted == ["fastpq.mir", "norito.mir"]
    assert checked == [("prover", "codec")]
    monkeypatch.setattr(sys, "argv", ["mir", "--check"])
    mir.main()
    assert checked == [("prover", "codec")] * 2


@pytest.fixture(scope="module")
def compiled():
    """Use the complete rustc output captured for a correspondence run."""
    path = os.environ.get("FASTPQ_TEST_MIR")
    if not path:
        pytest.skip("set FASTPQ_TEST_MIR to the directory produced by --emit")
    return tuple((Path(path) / name).read_text() for name in ("fastpq.mir", "norito.mir"))


def test_compiled_owners(mir, compiled):
    """Compare the complete libraries, including overloaded Rust method names."""
    mir.check(*compiled)


@pytest.fixture(scope="module")
def reviewed(compiled):
    """Keep compiler names, instructions and byte-for-byte source spans intact."""
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        module = importlib.import_module("fastpq_verifier_mir")
    p, c = compiled
    return module.owners(p, module.PROVER) | module.owners(c, module.CODEC)


@pytest.mark.parametrize(("key", "old", "new"), [
    ("frame", "VerifierLimits::for_segment", "other"),
    ("committed", "_0 = move _4;", "_0 = move _9;"),
    ("committed", " = &_4;", " = &_8;"),
    ("body", "DecodedProof::decode", "other"),
    ("decoded", "Context::for_relation", "other"),
    ("binding", "::statement_bytes(", "::other("),
    ("observer", "::Rejected {", "::Completed {"),
    ("notify", " = notify(", " = other("),
    ("decode", " = Ne(", " = Eq("),
    ("position", ".0: u32", ".1: u32"),
    ("proof", ".0: backend", ".1: backend"),
    ("plans", "exact_indices::<", "other::<"),
    ("indices", "Iterator>::eq::<", "Iterator>::ne::<"),
    ("bound", ").0: iroha_data_model::fastpq::FastpqCommitmentV1", ").1: iroha_data_model::fastpq::FastpqCommitmentV1"),
    ("bound", "0: bb114, 1: bb115", "0: bb115, 1: bb114"),
    ("canonical", "::into_value(", "::other("),
    ("scope", "::with::<", "::other::<"),
    ("slot", "checked_canonical_header(", "other("),
    ("header", "validate_header_flags(", "other("),
    ("payload", "::plain_payload::<", "::other::<"),
    ("plain", "::check_schema::<", "::other::<"),
    ("archive", "check_validated_archive_limit(", "other("),
    ("checksum", "crc64(", "other("),
    ("field", "decode_field_canonical_into_slot::<", "other::<"),
    ("scoped", "verify_exact_frame_with_layout_code::<", "other::<"),
    ("reencode", "compare_typed_frame::<", "other::<"),
    ("exact", "::is_complete(", "::other("),
])
def test_rustc_mutations(mir, reviewed, key, old, new):
    """These changes must fail structurally before comparing instruction hashes."""
    assert old in reviewed[key]
    graph = {name: mir.blocks(body) for name, body in reviewed.items()}
    graph[key] = mir.blocks(reviewed[key].replace(old, new))
    with pytest.raises(mir.Unsupported):
        mir.wrappers(graph)
        mir.byte_flow(graph["decode"])
        mir.codec_path(graph)
        mir.query_flow(graph["bound"])


def test_compiled_constants(mir, compiled, reviewed):
    prover, _ = compiled
    graphs = {"limits": mir.blocks(reviewed["limits"])}
    assert mir.limits(prover, graphs) == (77, 8388608, 500084)
    for name, value in [("deep_geometry::QUERY_COUNT", 77), ("MAX_FRAME_BYTES", 500084)]:
        prefix = f"const {name}: usize = const "
        changed = prover.replace(prefix + str(value), prefix + str(value - 1))
        assert mir.limits(changed, graphs) != (77, 8388608, 500084)
    for name in ("MAX_ALLOCATION_CHARGES", "MAX_SEQUENCE_ELEMENTS", "MAX_TOTAL_ELEMENTS",
                 "deep_proof::MAX_DECODE_DEPTH"):
        with pytest.raises(mir.Unsupported):
            mir.limits(prover.replace("const " + name + ":", "const other:"), graphs)


def test_other_instruction_changes(mir, compiled, reviewed):
    """A changed operand in an otherwise unchanged function must fail the pin."""
    prover, codec = compiled
    old = reviewed["bound"]
    changed = old.replace("const 30920_usize", "const 30921_usize")
    assert changed != old
    with pytest.raises(mir.Unsupported, match="review changed MIR instructions in bound"):
        mir.check(prover.replace(old, changed), codec)


def test_register_programs(mir, reviewed, tmp_path, monkeypatch):
    """Require exact equality even when a transfer leaves the CFG unchanged."""
    registers = mir.fastpq_mir_blocks
    graphs = {name: mir.blocks(body) for name, body in reviewed.items()}
    text = registers.render(graphs)
    assert text == registers.TARGET.read_text()
    assert text.count("Code : Code") == 17
    assert ".relay 135 134 91" in text
    assert ".next 85 56" in text
    path = tmp_path / "MirBlocks.lean"
    monkeypatch.setattr(registers, "TARGET", path)
    path.write_text(text.replace(".relay 135 134 91", ".relay 134 135 91"))
    with pytest.raises(mir.Unsupported, match="registers differ"):
        registers.check(graphs)


@pytest.mark.parametrize("owner,block,old,new", [
    ("decode", "bb12", "Ne(", "Eq("),
    ("bound", "bb91", "discriminant(_134)", "discriminant(_135)"),
    ("bound", "bb83", "discriminant(_125)", "discriminant(_124)"),
    ("bound", "bb91", "1: bb93", "0: bb93"),
    ("bound", "bb91", "otherwise: bb7", "otherwise: bb93"),
    ("header", "bb8", "move _12", "move _13"),
    ("scoped", "bb5", "20: bb8", "20: bb6"),
    ("committed", "bb5", "move _4", "move _9"),
    ("committed", "bb1", "&_4", "&_3"),
    ("committed", "bb2", "move _11", "move _10"),
    ("decode", "bb21", "move _28", "move _27"),
    ("decode", "bb23", "::Ok(", "::Err("),
    ("bound", "bb55", "::next(", "::skip("),
    ("archive", "bb5", "0: bb8, 1: bb7", "0: bb7, 1: bb8"),
])
def test_register_mutations(mir, reviewed, owner, block, old, new):
    """A mutation either changes the Lean input or is rejected during parsing."""
    regs = mir.fastpq_mir_blocks
    graph = mir.blocks(reviewed[owner])
    pc = int(block[2:])
    expected = regs.instruction(owner, pc, graph[block], graph)
    changed = [op.replace(old, new) for op in graph[block]]
    assert changed != graph[block]
    try:
        actual = regs.instruction(owner, pc, changed, graph)
    except mir.Unsupported:
        return
    assert actual != expected
