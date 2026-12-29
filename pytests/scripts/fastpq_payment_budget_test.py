"""Check payment budget coverage, child probes and the full compiled decoder."""

import importlib
import os
from pathlib import Path
import sys

import pytest


@pytest.fixture(scope="module")
def replay():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_payment_budget")


def test_caps(replay):
    cases = replay.vectors()
    assert len(cases) == len(set(cases.values())) == 3853
    assert list(cases)[:18] == [
        "wide", "exact", "sequence-0", "sequence-63", "sequence-64", "sequence-65",
        "field-0", "field-410", "field-411", "field-412", "elements-0", "elements-461",
        "elements-462", "elements-463", "allocated-0", "allocated-2713", "allocated-2714",
        "allocated-2715",
    ]
    assert cases["joint-31"] == replay.EDGE
    for k, value in replay.EDGE._asdict().items():
        for n in range(value + 2):
            assert cases[f"{k}-{n}"] == replay.Caps(**{k: n})


WIDE = ("wide 1048576 1048576 1048576 1048576 256 1048462 1047553 1 316 1535 "
        "1048146 1045986 1 0 0 1048146 1045978 1 0 0")


def test_independent_probes(replay):
    cases = {"wide": replay.Caps()}
    replay.validate_probes(cases, WIDE)
    for bad in ("", WIDE + " 1 462 2714", WIDE.replace("wide", "wrong"),
                WIDE.replace("1535", "1536"), WIDE.replace("316", "1048463"),
                WIDE.replace("1045978 1", "1045978 2"), WIDE.replace("256", "2")):
        with pytest.raises(ValueError):
            replay.validate_probes(cases, bad)


def test_compare_partial_debits(replay):
    cases = {"wide": replay.Caps(), "depth-2": replay.Caps(depth=2)}
    ok = "wide 1 462 2714\ndepth-2 0 330 2281"
    assert replay.validate(cases, ok, ok) == 1
    for bad in ("", ok + "\nx", ok.replace("330", "0"), ok.replace("2281", "2282")):
        with pytest.raises(ValueError):
            replay.validate(cases, ok, bad)
    for bad in (ok.replace("depth-2 0", "depth-2 1"), ok.replace("462", "461"),
                ok.replace("2281", "1048577"), ok.replace("330", "-1")):
        with pytest.raises(ValueError):
            replay.validate(cases, bad, bad)


def test_model_library_required(replay, tmp_path, monkeypatch):
    monkeypatch.setattr(replay, "libraries", lambda _: [])
    with pytest.raises(ValueError, match="iroha_model_base"):
        replay.compile_probe(tmp_path, tmp_path / "probe")


def test_whole_decision_not_available_to_lean(replay, tmp_path, monkeypatch):
    calls = []

    def run(command, **kwargs):
        if command[0] == "lean":
            folder = Path(kwargs["env"]["FASTPQ_PAYMENT_BUDGET"])
            assert (folder / "budget.txt").read_text() == WIDE
            assert not (folder / "whole.txt").exists()
            calls.append("lean")
            return "wide 1 462 2714"
        calls.append(command[1])
        return WIDE if command[1] == "children" else "wide 1 462 2713"

    monkeypatch.setattr(replay, "vectors", lambda: {"wide": replay.Caps()})
    monkeypatch.setattr(replay, "compile_probe", lambda *_: None)
    monkeypatch.setattr(replay.subprocess, "check_output", run)
    with pytest.raises(ValueError, match="mismatch at wide"):
        replay.compare(tmp_path, tmp_path / "comparison")
    assert calls == ["children", "lean", "whole"]
    assert not (tmp_path / "comparison").exists()


def test_cli(replay, tmp_path, monkeypatch):
    calls = []
    monkeypatch.setenv("LEAN_PATH", str(tmp_path))
    monkeypatch.setenv("FASTPQ_REVEAL_DEPS", str(tmp_path))
    monkeypatch.setattr(replay, "compare", lambda *args: calls.append(args))
    monkeypatch.setattr(sys, "argv", ["replay"])
    replay.main()
    monkeypatch.setattr(sys, "argv", ["replay", "--deps", "dir", "--output", "rows"])
    replay.main()
    assert calls == [(tmp_path, None), (Path("dir"), Path("rows"))]


def test_compiled_payment(replay, tmp_path):
    deps = os.getenv("FASTPQ_REVEAL_DEPS")
    paths = os.getenv("LEAN_PATH", "").split(os.pathsep)
    if not deps or not any((Path(p) / "FastpqCompoundDebit.olean").is_file() for p in paths):
        pytest.skip("requires current Rust libraries and compiled payment modules")
    replay.compare(Path(deps), tmp_path)
    whole = (tmp_path / "whole.txt").read_text()
    assert whole == (tmp_path / "lean.txt").read_text()
    assert (tmp_path / "budget.txt").read_text().splitlines()[0] == WIDE
    for row in ("depth-2 0 330 2281", "sequence-64 0 115 1800", "elements-461 0 430 2650",
                "allocated-2713 0 462 2682", "joint-31 1 462 2714"):
        assert row in whole.splitlines()
