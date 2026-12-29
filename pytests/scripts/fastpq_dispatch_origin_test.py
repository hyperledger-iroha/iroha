"""Replay and mutation checks for the two origin selectors and three closures."""

import importlib
import os
from pathlib import Path
import subprocess
import sys

import pytest


@pytest.fixture(scope="module")
def origin():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_origin")


@pytest.fixture(scope="module")
def reviewed(origin):
    mir = os.environ.get("FASTPQ_TEST_CORE_MIR")
    if not mir:
        pytest.skip("set FASTPQ_TEST_CORE_MIR to Core MIR or the five-item origin selection")
    return origin.read(Path(mir))


def test_missing_owner(origin):
    with pytest.raises(ValueError, match="missing compiler items"):
        origin.items(b"fn unrelated() -> () {\n}\n")


def test_origin_items(origin, reviewed):
    data = origin.selection(reviewed)
    assert origin.items(data) == reviewed
    relocated = data.replace(b"<impl at crates/", b"<impl at /new checkout/crates/")
    relocated = relocated.replace(b"{closure@crates/", b"{closure@/new checkout/crates/")
    assert relocated != data and origin.items(relocated) == reviewed
    for changed in (data + data, data[:-2], data.replace(reviewed["batch"].encode(), b"")):
        with pytest.raises(ValueError):
            origin.items(changed)


def test_origin_replay(origin, reviewed, tmp_path):
    targets = {
        "derived": "7 3,2,9 6 5,4,2,9 6 6 - 8 1 -",
        "direct": "1 32 6,3 6,4 5 7,6 31 8 11,10,9 15 13 12 15 14 15 16 17 28,18 19 20,28 21 22 "
                  "23,28 24 25 26,28 27 29,28 31 30 31 - 33 2",
        "batch": "2,1,4 3 3 - -",
        "ptr": "1 -",
        "item": "-",
    }
    rows = "".join(f"{label} {bb} {edges} -\n" for label, graph in targets.items()
                   for bb, edges in enumerate(graph.split()))
    assert len(rows.splitlines()) == 52 and origin.check(reviewed) == rows.encode()
    mir, lean, out = (tmp_path / name for name in ("core.mir", "edges.txt", "selection.mir"))
    data = origin.selection(reviewed)
    mir.write_bytes(b"fn other() -> () {\n}\n\n" + data)
    lean.write_text(rows)
    cmd = [sys.executable, "-B", origin.__file__, "--mir", mir, "--lean", lean, "--extract", out]
    proc = subprocess.run(cmd, check=True, text=True, capture_output=True)
    assert "5 lifecycle origin items and 52 MIR blocks" in proc.stdout
    assert out.read_bytes() == data and origin.read(out) == reviewed
    out.unlink()
    for bad in (rows.replace("2,1,4", "1,2,4"), rows.replace("ptr ", "batch "), rows.rstrip(),
                rows.replace("direct 0 1 -", "direct 0 1 2")):
        lean.write_text(bad)
        failed = subprocess.run(cmd, text=True, capture_output=True)
        assert failed.returncode and "origin edges differ" in failed.stderr and not out.exists()
    lean.write_text(rows)
    for path in (mir, lean):
        out.hardlink_to(path)
        failed = subprocess.run(cmd, text=True, capture_output=True)
        assert failed.returncode and "do not replace input" in failed.stderr
        out.unlink()


@pytest.mark.parametrize(("key", "old", "new"), [
    ("derived", "callback_index: move _9", "callback_index: move _7"),
    ("derived", "as InvocationPolicy).0:", "as InvocationPolicy).1:"),
    ("direct", "switchInt(copy _5)", "switchInt(copy _4)"),
    ("direct", "::execution_callback_active(copy _1)", "::execution_callback_active(copy _2)"),
    ("direct", "[0: bb11, 4: bb10", "[0: bb10, 4: bb11"),
    ("direct", "(copy _17, copy _4)", "(copy _17, copy _5)"),
    ("direct", "(copy _14, copy _4)", "(copy _14, copy _5)"),
    ("direct", "instruction: copy _3", "instruction: copy _2"),
    ("direct", "((*_1).97:", "((*_1).96:"),
    ("direct", "::from(copy _18)", "::from(copy _35)"),
    ("direct", "::hash(copy _2)", "::hash(copy _1)"),
    ("direct", "::is_none(move _37)", "::is_some(move _37)"),
    ("direct", "::try_from(copy _4)", "::try_from(copy _5)"),
    ("direct", "move _38, copy _6", "move _38, copy _7"),
    ("batch", "0: bb2, 1: bb1", "0: bb1, 1: bb2"),
    ("batch", "as Instruction).0:", "as Instruction).1:"),
    ("ptr", "std::ptr::eq", "std::cmp::eq"),
    ("ptr", "move _3, move _4", "move _3, move _3"),
    ("item", "item_index: copy _2", "item_index: copy _1"),
])
def test_operands_before_fingerprinting(origin, reviewed, key, old, new):
    assert reviewed[key].count(old) == 1
    parts = {**reviewed, key: reviewed[key].replace(old, new)}
    with pytest.raises(ValueError):
        origin.operands({k: origin.Function(k, text) for k, text in parts.items()})


@pytest.mark.parametrize("key", ["derived", "direct", "batch", "ptr", "item"])
def test_whole_item_digest(origin, reviewed, key):
    body = reviewed[key].replace("debug ", "debug changed_", 1)
    with pytest.raises(ValueError, match=f"unreviewed MIR in {key}"):
        origin.check({**reviewed, key: body})
