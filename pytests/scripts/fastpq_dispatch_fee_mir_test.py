"""MIR dataflow checks for the signed owner and its original instruction."""

import importlib
import os
from pathlib import Path
import subprocess
import sys

import pytest


@pytest.fixture(scope="module")
def fee():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_dispatch_fee_mir")


@pytest.fixture(scope="module")
def reviewed(fee):
    path = os.environ.get("FASTPQ_TEST_CORE_MIR")
    if not path:
        pytest.skip("set FASTPQ_TEST_CORE_MIR to Core MIR or the fee selection")
    return fee.read(Path(path))


def test_missing(fee):
    with pytest.raises(ValueError, match="missing compiler items"):
        fee.items(b"fn unrelated() {\n}\n")


def test_selection(fee, reviewed):
    data = fee.selection(reviewed)
    assert len(reviewed) == 9 and fee.items(data) == reviewed
    moved = data.replace(b"<impl at crates/", b"<impl at /renamed checkout/crates/")
    assert moved != data and fee.items(moved) == reviewed
    for damaged in (data + data, data[:-2], data.replace(reviewed["transaction"].encode(), b"")):
        with pytest.raises(ValueError):
            fee.items(damaged)


def test_replay(fee, reviewed, tmp_path):
    rows = fee.check(reviewed)
    assert len(rows.splitlines()) == 35
    assert rows.count(b"transaction 0 field transaction 1 transaction 0\n") == 2
    assert b"body 352 pass body 2,3,4,501 meter 2,3,4,5\n" in rows
    assert rows.endswith(b"meter 84 originTrue meter 135,13,83,82,3 meter 134\n")
    mir, lean, output = (tmp_path / name for name in ("input.mir", "fee.txt", "output.mir"))
    mir.write_bytes(fee.selection(reviewed))
    lean.write_bytes(rows)
    cmd = [sys.executable, "-B", fee.__file__, "--mir", mir, "--lean", lean, "--extract", output]
    proc = subprocess.run(cmd, check=True, text=True, capture_output=True)
    assert "Matched Lean fee projection" in proc.stdout
    assert fee.read(output) == reviewed
    output.unlink()
    for path in (mir, lean):
        output.hardlink_to(path)
        failed = subprocess.run(cmd, text=True, capture_output=True)
        assert failed.returncode and "do not replace input" in failed.stderr
        output.unlink()
    for bad in (rows.rstrip(), rows.replace(b"135,13,83", b"135,14,83"), rows.replace(b"originTrue", b"pass")):
        lean.write_bytes(bad)
        failed = subprocess.run(cmd, text=True, capture_output=True)
        assert failed.returncode and "fee projection differs" in failed.stderr
        assert not output.exists()


@pytest.mark.parametrize(("key", "old", "new"), [
    ("external", "copy _32, copy _2, copy _3, copy _4", "copy _31, copy _2, copy _3, copy _4"),
    ("signed", "_55 = &_56;", "_55 = &_57;"),
    ("signed", "validate_stateful_admission(copy _55", "validate_stateful_admission(copy _56"),
    ("signed", "validate_transaction_with_runtime_executor(copy _55", "validate_transaction_with_runtime_executor(copy _63"),
    ("fee_input", "transaction: copy _1", "transaction: copy _2"),
    ("transaction", "((*_1).0:", "((*_1).1:"),
    ("validate", "::authority(copy _5)", "::authority(copy _1)"),
    ("validate", "copy _4, copy _1, copy _3)", "copy _1, copy _4, copy _3)"),
    ("execute_fee", "execute_transaction_body(copy _1, copy _2, copy _3, copy _4",
     "execute_transaction_body(copy _1, copy _2, copy _4, copy _3"),
    ("body", "_6 = copy ((*_4).0:", "_6 = copy ((*_4).1:"),
    ("body", "copy _4, copy _501, move _505", "copy _4, copy _502, move _505"),
    ("original", "::as_ref(copy _3)", "::as_ref(copy _4)"),
    ("meter", "_13 = copy ((*_4).0:", "_13 = copy ((*_4).1:"),
    ("meter", "::enumerate(move _77)", "::enumerate(move _76)"),
    ("meter", "_82 = copy (((_79", "_82 = copy (((_78"),
    ("meter", "_135 = &(*_2)", "_135 = &(*_1)"),
    ("meter", "move _135, copy _13", "move _135, copy _12"),
    ("meter", "move _135, copy _13, copy _83, copy _82, const true",
     "move _135, copy _13, copy _83, copy _82, const false"),
    ("meter", "_139 = &_82;", "_139 = &_83;"),
    ("meter", "authority: copy _3, isi: copy _83", "authority: copy _3, isi: copy _84"),
])
def test_changes_visible_before_fingerprinting(fee, reviewed, key, old, new):
    source = reviewed[key]
    assert source.count(old) == 1
    changed = {**reviewed, key: source.replace(old, new)}
    try:
        actual = fee.project(changed)
    except ValueError:
        return
    assert actual != fee.project(reviewed)


def test_hash_covers_other_blocks(fee, reviewed):
    changed = {**reviewed, "meter": reviewed["meter"].replace("debug ", "debug renamed_", 1)}
    assert fee.project(changed) == fee.project(reviewed)
    with pytest.raises(ValueError, match="unreviewed MIR in meter"):
        fee.check(changed)
