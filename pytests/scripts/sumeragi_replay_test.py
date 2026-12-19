"""Controls for fresh capture generation and kernel replay."""

import importlib
from pathlib import Path

import pytest


@pytest.fixture
def runner(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_replay")


def test_empty_cargo_filter_cannot_pass(runner, tmp_path, monkeypatch):
    # Cargo exits successfully if a named test disappears. Both exports must exist.
    calls = []
    monkeypatch.setattr(runner.subprocess, "run", lambda args, **kw: calls.append(args))
    with pytest.raises(SystemExit, match="Missing Sumeragi trace"):
        runner.replay(tmp_path / "restart", tmp_path / "silent", generate=True)
    assert [cmd[0] for cmd in calls] == ["cargo"]
    assert calls[0][-3:] == [runner.TEST, "--", "--exact"]


def test_both_fresh_captures_are_passed_to_lean(runner, tmp_path, monkeypatch):
    calls = []
    restart, silent = tmp_path / "restart", tmp_path / "silent"

    def run(args, *, cwd, check, env=None):
        calls.append(args)
        assert check
        if args[0] == "cargo" or "lean" in args:
            assert env["SUMERAGI_LEAN_TRACE_OUT"] == str(restart)
            assert env["SUMERAGI_LEAN_SILENT_OUT"] == str(silent)
        if args[0] == "cargo":
            assert cwd == runner.ROOT
            restart.touch()
            silent.touch()
        else:
            assert cwd == runner.LEAN

    monkeypatch.setattr(runner.subprocess, "run", run)
    runner.replay(restart, silent, generate=True)
    assert [cmd[0] for cmd in calls] == ["cargo", "lake", "lake"]
    assert calls[-1][-1] == "tools/SumeragiReplay.lean"
