"""Lossless q77 MIR quotations and proposed register tables."""

import copy
import importlib
import json
import os
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def modules():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        return (importlib.import_module("fastpq_mir_extract"),
                importlib.import_module("fastpq_verifier_mir"))


@pytest.mark.parametrize("text", [
    r'_3 = const "path\\with\"quotes";', " " * 2048,
    "_6 = {closure@crates/fastpq_prover/src/backend/deep_engine.rs:261:19: 261:21};",
])
def test_lossless_quotation(modules, text):
    extract, _ = modules
    assert json.loads(extract.quote(text)) == text


@pytest.mark.parametrize("text", ["", "_0\0", "é", "bb0:\n", "a\tb", "\x7f", "a" * 2049])
def test_reject_lines_outside_grammar(modules, text):
    extract, _ = modules
    with pytest.raises(extract.Unsupported, match="line grammar"):
        extract.quote(text)


@pytest.fixture
def small(modules, monkeypatch, tmp_path):
    """Exercise a call, a relay to the return register and a three-way switch."""
    extract, _ = modules
    graphs = {
        "frame": {
            "bb0": ["_6 = copy (_1.0: usize);", "_5 = limits(move _6) -> [return: bb1, unwind continue];"],
            "bb1": ["_0 = verify(move _5) -> [return: bb2, unwind continue];"],
            "bb2": ["return;"],
        },
        "committed": {"bb5": ["_0 = move _4;", "return;"]},
        "scoped": {"bb5": ["switchInt(copy _4) -> [4: bb7, 20: bb8, otherwise: bb6];"]},
    }
    monkeypatch.setattr(extract.mir, "CALLS", {k: extract.mir.CALLS[k] for k in graphs})
    monkeypatch.setattr(extract, "TARGET", tmp_path / "MirCapture.lean")
    return extract, graphs


def test_capture_preserves_operations_and_extra_nodes(small):
    extract, graphs = small
    text = extract.capture(graphs)
    pos = 0
    for graph in graphs.values():
        for label, ops in graph.items():
            for line in [label + ": {", *ops]:
                token = json.dumps(line)
                pos = text.index(token, pos) + len(token)
    assert ".call .enter 0 2" in text
    assert ".relay 4 0 256" in text and "(256,.ret)" in text
    assert ".compare .badCompression 7 256" in text
    assert "(256,.compare .badEncoding 8 6)" in text
    extract.TARGET.write_text(text, encoding="utf-8")
    extract.check(graphs)
    extract.TARGET.write_text(text.replace(".call .enter 0 2", ".call .enter 4 2"), encoding="utf-8")
    with pytest.raises(extract.Unsupported, match="MIR text differs"):
        extract.check(graphs)


def test_refuse_unrecognized_return_transfer(small):
    extract, graphs = small
    graphs["committed"]["bb5"][0] = "_0 = move _9;"
    with pytest.raises(extract.Unsupported, match="before return"):
        extract.capture(graphs)


@pytest.fixture(scope="module")
def compiled(modules):
    """Read normal MIR with the same owner selectors as the command-line gate."""
    path = os.environ.get("FASTPQ_TEST_MIR")
    if not path:
        pytest.skip("set FASTPQ_TEST_MIR to the directory produced by --emit")
    extract, verifier = modules
    graphs = {}
    for filename, owners in [("fastpq.mir", verifier.PROVER), ("norito.mir", verifier.CODEC)]:
        bodies = verifier.owners((Path(path) / filename).read_text(encoding="utf-8"), owners)
        graphs.update({k: verifier.blocks(v) for k, v in bodies.items() if k in extract.mir.CALLS})
    assert len(graphs) == 17
    assert sum(map(len, graphs.values())) == 336
    extract.check(graphs)
    return graphs


@pytest.mark.parametrize(("owner", "block", "old", "new"), [
    ("frame", "bb0", "_1.0", "_1.1"),
    ("frame", "bb0", "VerifierLimits::for_segment", "VerifierLimits::exact"),
    ("frame", "bb1", "return: bb2", "return: bb0"),
    ("frame", "bb1", "_0 = ", "_8 = "),
    ("committed", "bb0", "261:19", "261:20"),
    ("committed", "bb1", " = &_4;", " = &_9;"),
    ("committed", "bb4", "unwind: bb6", "unwind continue"),
    ("scoped", "bb5", "20: bb8", "20: bb7"),
])
def test_compiled_instruction_drift(modules, compiled, owner, block, old, new):
    """Check edits to control operands and to text that leaves those operands intact."""
    extract, _ = modules
    changed = copy.deepcopy(compiled)
    ops = changed[owner][block]
    index = next(i for i, op in enumerate(ops) if old in op)
    ops[index] = ops[index].replace(old, new, 1)
    with pytest.raises(extract.Unsupported, match="MIR text differs"):
        extract.check(changed)
