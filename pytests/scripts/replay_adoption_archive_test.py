"""Keep the operator archive run separate from synthetic tests, with explicit coverage."""

from pathlib import Path
import subprocess

import pytest

from scripts import replay_adoption_archive as replay


def test_every_suite_has_real_archive_cases():
    for package, binary in replay.SUITES.values():
        files = replay.sources(package, binary)
        names = replay.cases(files)
        assert names
        assert any("proof_bytes_match" not in name for name in names)


def test_archive_cases_refuse_invalid_or_repeated_markers(tmp_path):
    fixture = tmp_path / "sample.rs"
    for content in ("", replay.MARKER, (replay.MARKER + "\nfn sample() {}\n") * 2):
        fixture.write_text(content, encoding="utf-8")
        with pytest.raises(ValueError):
            replay.cases([fixture])


def test_replay_requires_a_named_pass_for_each_case(monkeypatch, tmp_path):
    monkeypatch.setattr(replay, "cases", lambda _: ["one", "two"])
    output = "test history::one ... ok\ntest history::two ... ok\n"

    def fake_run(command, **kwargs):
        assert "--ignored" in command
        assert command[-2:] == ["one", "two"]
        assert kwargs["env"][replay.ARCHIVE] == str(tmp_path)
        return subprocess.CompletedProcess(command, 0, stdout=output)

    monkeypatch.setattr(subprocess, "run", fake_run)
    replay.replay("history", tmp_path)
    output = "test history::one ... ok\n"
    with pytest.raises(ValueError, match="did not match"):
        replay.replay("history", tmp_path)


def test_replay_accepts_only_an_external_directory(tmp_path, monkeypatch):
    project = tmp_path / "repo"
    project.mkdir()
    monkeypatch.setattr(replay, "ROOT", project)
    seen: list[tuple[str, Path]] = []
    monkeypatch.setattr(replay, "replay", lambda suite, path: seen.append((suite, path)))
    monkeypatch.setattr("sys.argv", ["replay", str(project)])
    with pytest.raises(SystemExit):
        replay.main()
    assert not seen
    monkeypatch.setattr("sys.argv", ["replay", str(tmp_path), "--suite", "snapshot"])
    assert replay.main() == 0
    assert seen == [("snapshot", tmp_path.resolve())]


def test_cut_specific_inputs_do_not_disable_independent_history_tests(tmp_path, monkeypatch):
    monkeypatch.setattr(replay, "BIN", tmp_path)
    cut = tmp_path / "taira-cut-run.rs"
    cut.write_text("", encoding="utf-8")
    module = tmp_path / "shared.rs"
    module.write_text(
        f"#[tokio::test]\n{replay.MARKER}\nasync fn original() {{}}\n"
        f'#[test]\n#[cfg_attr(\n    feature = "cut-run",\n    {replay.MARKER[2:-1]}\n)]\n'
        "fn signed_choices() {}\n",
        encoding="utf-8",
    )
    assert replay.cases([module]) == ["original"]
    assert replay.cases([module, cut]) == ["original", "signed_choices"]


@pytest.mark.parametrize("suite", ["daemon", "torii", "history"])
def test_only_node_replays_reserve_native_worker_stacks(monkeypatch, tmp_path, suite):
    monkeypatch.setenv("RUST_MIN_STACK", "4194304")
    monkeypatch.setattr(replay, "cases", lambda _: ["one"])

    def fake_run(command, **kwargs):
        expected = "4194304" if suite == "history" else str(32 * 1024 * 1024)
        assert kwargs["env"]["RUST_MIN_STACK"] == expected
        return subprocess.CompletedProcess(command, 0, stdout="test check::one ... ok\n")

    monkeypatch.setattr(subprocess, "run", fake_run)
    replay.replay(suite, tmp_path)
    assert replay.os.environ["RUST_MIN_STACK"] == "4194304"
