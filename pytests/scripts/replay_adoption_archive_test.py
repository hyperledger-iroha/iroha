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
