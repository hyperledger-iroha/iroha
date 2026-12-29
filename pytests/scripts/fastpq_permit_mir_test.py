"""Mutation and translation tests for Core's quantity permit MIR methods and key predicates."""

import importlib
from pathlib import Path
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def permit(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_permit_mir")


@pytest.fixture
def retained(permit):
    return permit.FIXTURE.read_bytes().decode()


def compiler_output(permit, retained):
    """Supply rustc-style source coordinates in a different checkout."""
    return retained.replace(
        f"<impl at {permit.SOURCE}>",
        f"<impl at /work/another checkout/{permit.SOURCE}:311:1: 311:41>",
    ).replace(
        f"{{closure@{permit.SOURCE}}}",
        f"{{closure@/work/another checkout/{permit.SOURCE}:622:13: 622:23}}",
    )


def test_complete_projection(permit, retained):
    mir = compiler_output(permit, retained)
    generated = permit.program(retained, mir)
    assert generated == permit.program(retained)
    permit.check(permit.LEAN.read_text() + "\n" + permit.KEY.read_text(), generated)
    consume, applied, drop, finish, balance, retirement, supply = generated.split("\n\n")
    assert [len(table.splitlines()) - 1 for table in (consume, applied, drop, finish)] == [20, 5, 3, 10]
    assert [len(table.splitlines()) - 1 for table in (balance, retirement, supply)] == [6, 8, 6]
    assert ".variant 0 2 1," in balance and ".balance 3," in balance
    assert ".variant 1 2 1," in supply and ".supply 3," in supply
    assert ".variant 2 2 1," in retirement and ".retirement 3," in retirement
    assert ".incarnation 5,\n   .branch 1 6," in retirement
    assert ".before 9 19," in consume
    assert ".after 11 19," in consume
    assert ".cleanKey 16,\n   .owns 16 18]" in consume
    assert ".increment 1 3," in applied and ".cleanPermit 4," in applied
    assert ".applied 1 2," in drop and ".poison 2," in drop
    assert ".unequal 5 4," in finish and ".cleanPlan 9," in finish


@pytest.mark.parametrize(
    ("original", "changed"),
    [
        ("_6 = Eq(move _7, move _8)", "_6 = Ne(move _7, move _8)"),
        ("_4 = Ne(move _5, move _6)", "_4 = Eq(move _5, move _6)"),
        ("ne(move _23, move _25)", "ne(move _23, move _29)"),
        ("_29 = &_4;", "_29 = &_3;"),
        ("0: bb12, otherwise: bb8", "0: bb8, otherwise: bb12"),
        ("success: bb6, unwind: bb19", "success: bb6, unwind: bb16"),
        ("0: bb16, otherwise: bb18", "0: bb18, otherwise: bb16"),
        ("drop(_2) -> [return: bb16", "drop(_1) -> [return: bb16"),
        ("drop(_1) -> [return: bb9", "drop(_1) -> [return: bb7"),
        ("unwind terminate(cleanup)", "unwind continue"),
        ("(_1.3: bool) = const true;", "(_1.3: bool) = const false;"),
        ("(*_3) = const true;", "(*_3) = const false;"),
        ("copy (_1.1: &mut usize)", "copy (_1.2: &mut usize)"),
        ("2: bb2, otherwise: bb1", "1: bb2, otherwise: bb1"),
        ("::Some(move _12)", "::None"),
        ("copy _16) -> [return: bb5", "copy _14) -> [return: bb5"),
        ("as Balance).0:", "as Supply).0:"),
        ("copy (_1.0: &&ivm::AssetDefinitionId)", "copy (_1.1: &&ivm::AssetDefinitionId)"),
        ("copy _16) -> [return: bb5, unwind continue", "copy _16) -> [return: bb5, unwind unreachable"),
        ("let mut _34: bool;", "let _34: bool;"),
        ("_3: &Q, _4: &Q", "_3: &K, _4: &Q"),
        ("return;", "return; // span:12:2: 12:5"),
        ("    debug self => _1;", "   debug self => _1;"),
    ],
)
def test_reject_mir_or_fixture_drift(permit, retained, original, changed):
    assert original in retained
    mutated = retained.replace(original, changed, 1)
    with pytest.raises(ValueError, match="differs from the retained"):
        permit.program(retained, compiler_output(permit, mutated))
    with pytest.raises(ValueError, match="unreviewed"):
        permit.program(mutated)


def test_owner_identity(permit, retained):
    emitted = compiler_output(permit, retained)
    unrelated = "fn unrelated() {\n    bb0: {\n        return;\n    }\n}\n"
    assert permit.program(retained, unrelated + emitted) == permit.program(retained)
    for malformed in (
        emitted + emitted,
        emitted.replace("::finish(", "::finish_other("),
        emitted.replace("src/state/", "src/elsewhere/"),
        emitted.replace(":311:1: 311:41", ":bad"),
        emitted.replace(":622:13: 622:23", ":bad"),
        emitted.replace("::consume_balance::{closure#0}", "::consume_balance::{closure#1}"),
        emitted.rstrip()[:-1],
    ):
        with pytest.raises(ValueError):
            permit.program(retained, malformed)
    with pytest.raises(ValueError, match="noncanonical"):
        permit.program(unrelated + retained)


def test_lean_table_drift(permit, retained):
    generated = permit.program(retained)
    lean = permit.LEAN.read_text() + "\n" + permit.KEY.read_text()
    for change in (
        lean.replace(".key 7 19,", ".key 7 18,"),
        lean.replace(".cleanPermit 4,", ".cleanPermit 2,"),
        lean.replace(".incarnation 5,", ".incarnation 7,"),
        lean + "\n" + generated,
    ):
        with pytest.raises(ValueError):
            permit.check(change, generated)


def test_command(permit, retained, tmp_path):
    command = [sys.executable, "-B", permit.__file__, "--check"]
    result = subprocess.run(command, capture_output=True, text=True, check=True)
    assert "retained fixture only" in result.stdout
    path = tmp_path / "core.mir"
    path.write_text(compiler_output(permit, retained), encoding="utf-8")
    command.extend(["--mir", str(path), "--print-lean"])
    result = subprocess.run(command, capture_output=True, text=True, check=True)
    assert result.stdout == permit.program(retained) + "\n"
    path.write_bytes(path.read_bytes().replace(b"resume;", b"return;", 1))
    rejected = subprocess.run(command, capture_output=True, text=True, check=False)
    assert rejected.returncode != 0
    assert "applied differs" in rejected.stderr
