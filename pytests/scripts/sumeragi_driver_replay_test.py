"""Check fresh capture generation and failure propagation for the node replay."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture
def runner(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_driver_replay")


def test_fresh_rust_capture_reaches_kernel(runner, tmp_path, monkeypatch):
    path = tmp_path / "fresh.trace"
    calls = []

    def run(argv, *, cwd, check, env=None):
        assert check
        calls.append(argv)
        if argv[0] == "cargo":
            assert cwd == runner.ROOT
            assert argv[-2:] == ["--test", "sumeragi_driver_replay"]
            Path(env["SUMERAGI_LEAN_DRIVER_TRACE"]).write_text("observations\n")
        elif argv[1] == "env":
            assert cwd == runner.LEAN
            assert Path(env["SUMERAGI_LEAN_DRIVER_TRACE"]).read_text() == "observations\n"

    monkeypatch.setattr(runner.subprocess, "run", run)
    runner.replay(path, generate=True)
    assert [argv[0] for argv in calls] == ["cargo", "lake", "lake"]
    assert calls[-1][-1] == "tools/SumeragiDriverReplay.lean"


def test_empty_rust_test_cannot_pass(runner, tmp_path, monkeypatch):
    calls = []
    monkeypatch.setattr(runner.subprocess, "run", lambda argv, **kw: calls.append(argv))
    with pytest.raises(SystemExit, match="Missing Sumeragi node driver trace"):
        runner.replay(tmp_path / "absent.trace", generate=True)
    assert [argv[0] for argv in calls] == ["cargo"]


@pytest.mark.parametrize("failure", ["cargo", "kernel"])
def test_failed_producer_or_proof_propagates(runner, tmp_path, monkeypatch, failure):
    path = tmp_path / "previous.trace"
    if failure != "cargo":
        path.write_text("invalid\n")
    calls = []

    def run(argv, **kwargs):
        calls.append(argv)
        if argv[0] == "cargo" or argv[1] == "env":
            raise subprocess.CalledProcessError(1, argv)

    monkeypatch.setattr(runner.subprocess, "run", run)
    with pytest.raises(subprocess.CalledProcessError):
        runner.replay(path, generate=failure == "cargo")
    assert [argv[0] for argv in calls] == (["cargo"] if failure == "cargo" else ["lake", "lake"])


def test_both_native_captures_checked_separately(runner, tmp_path, monkeypatch):
    driver, votes = tmp_path / "driver", tmp_path / "votes"
    checked = []

    def run(argv, *, cwd, check, env=None):
        assert check
        if argv[0] == "cargo":
            Path(env["SUMERAGI_LEAN_DRIVER_TRACE"]).write_text("timeout")
            Path(env["SUMERAGI_LEAN_VOTE_TRACE"]).write_text("votes")
        elif argv[1] == "build":
            assert argv[2:] == ["Sumeragi.DriverReplay", "Sumeragi.VoteReplay"]
        else:
            checked.append(argv[-1])

    monkeypatch.setattr(subprocess, "run", run)
    runner.replay(driver, True, votes=votes)
    assert checked == ["tools/SumeragiDriverReplay.lean", "tools/SumeragiVoteReplay.lean"]


def test_missing_votes_cannot_reuse_a_timeout(runner, tmp_path, monkeypatch):
    driver, votes = tmp_path / "driver", tmp_path / "votes"
    def timeout_only(argv, **kwargs):
        assert argv[0] == "cargo"
        driver.write_text("timeout")

    monkeypatch.setattr(subprocess, "run", timeout_only)
    with pytest.raises(SystemExit, match="Missing Sumeragi received vote trace"):
        runner.replay(driver, True, votes=votes)
    with pytest.raises(FileExistsError):
        runner.replay(driver, True, votes=votes)


def test_vote_only_capture(runner, tmp_path, monkeypatch):
    votes = tmp_path / "votes"
    votes.write_text("votes")
    calls = []
    monkeypatch.setattr(subprocess, "run", lambda argv, **kwargs: calls.append(argv))
    runner.replay(None, False, votes=votes)
    assert calls == [["lake", "build", "Sumeragi.VoteReplay"], ["lake", "env", "lean", "tools/SumeragiVoteReplay.lean"]]


def test_application_capture_is_required_and_checked(runner, tmp_path, monkeypatch):
    capture = tmp_path / "apply"
    calls = []
    monkeypatch.setattr(subprocess, "run", lambda argv, **kwargs: calls.append(argv))
    with pytest.raises(SystemExit, match="Missing Sumeragi certified block application trace"):
        runner.replay(None, True, application=capture)
    capture.write_text("observations\n")
    runner.replay(None, False, application=capture)
    assert calls[1:] == [
        ["lake", "build", "Sumeragi.ApplyReplay"],
        ["lake", "env", "lean", "tools/SumeragiApplyReplay.lean"],
    ]


def test_storage_capture_requires_feature_and_producer_output(runner, tmp_path, monkeypatch):
    capture = tmp_path / "store"
    calls = []
    monkeypatch.setattr(subprocess, "run", lambda argv, **kw: calls.append(argv))
    with pytest.raises(SystemExit, match="Missing Sumeragi Kura storage trace"):
        runner.replay(None, True, store=capture)
    assert calls[0][calls[0].index("--features") + 1] == "iroha-core-tests"
    capture.write_text("observations\n")
    runner.replay(None, False, store=capture)
    assert calls[1:] == [
        ["lake", "build", "Sumeragi.StoreReplay"],
        ["lake", "env", "lean", "tools/SumeragiStoreReplay.lean"],
    ]


def test_joined_capture_is_required_and_checked(runner, tmp_path, monkeypatch):
    joined = tmp_path / "joined"
    calls = []
    monkeypatch.setattr(subprocess, "run", lambda argv, **kw: calls.append(argv))
    with pytest.raises(SystemExit, match="Missing Sumeragi joined quorum"):
        runner.replay(None, True, joined=joined)
    joined.write_text("observations\n")
    runner.replay(None, False, joined=joined)
    assert calls[1:] == [
        ["lake", "build", "Sumeragi.JoinedReplay"],
        ["lake", "env", "lean", "tools/SumeragiJoinedReplay.lean"],
    ]
