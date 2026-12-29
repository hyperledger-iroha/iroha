"""Unit tests for the isolated Cargo build profiler."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest


MODULE_PATH = Path(__file__).resolve().parents[1] / "profile_build.py"
SPEC = importlib.util.spec_from_file_location("profile_build", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def test_default_scenario_profiles_shipping_workspace_leaves() -> None:
    assert MODULE.SCENARIOS["default"] == ("build", "--locked", "--timings")


def test_validate_target_dir_refuses_implicit_cache_reuse(tmp_path: Path) -> None:
    target = tmp_path / "profile-target"
    target.mkdir()
    (target / "artifact").write_bytes(b"artifact")

    with pytest.raises(ValueError, match="pass --reuse"):
        MODULE.validate_target_dir(target, reuse=False)
    assert MODULE.validate_target_dir(target, reuse=True) == target.resolve()


def test_validate_target_dir_creates_isolated_directory(tmp_path: Path) -> None:
    target = tmp_path / "new" / "target"
    resolved = MODULE.validate_target_dir(target, reuse=False)
    assert resolved.is_dir()
    assert not any(resolved.iterdir())


def test_directory_size_ignores_symlinks(tmp_path: Path) -> None:
    target = tmp_path / "target"
    target.mkdir()
    (target / "artifact").write_bytes(b"1234")
    (target / "artifact-link").symlink_to(target / "artifact")

    assert MODULE.directory_size(target) == 4


def test_directory_size_excludes_cargo_timing_reports(tmp_path: Path) -> None:
    target = tmp_path / "target"
    timings = target / "cargo-timings"
    timings.mkdir(parents=True)
    (target / "artifact").write_bytes(b"1234")
    (timings / "cargo-timing.html").write_bytes(b"not-an-artifact")

    assert MODULE.directory_size(
        target,
        excluded_prefixes=MODULE.TARGET_SIZE_EXCLUDED_PREFIXES,
    ) == 4


def test_parse_cargo_messages_counts_fresh_and_rebuilt_units() -> None:
    output = "\n".join(
        (
            json.dumps({"reason": "compiler-artifact", "fresh": True}),
            json.dumps({"reason": "compiler-artifact", "fresh": False}),
            json.dumps({"reason": "compiler-artifact", "fresh": False}),
            json.dumps(
                {
                    "reason": "compiler-message",
                    "message": {"rendered": "error: example\n"},
                }
            ),
            "non-JSON Cargo noise",
        )
    )

    units, diagnostics = MODULE.parse_cargo_messages(output)

    assert units == MODULE.CargoUnitCounts(fresh=1, rebuilt=2)
    assert units.total == 3
    assert diagnostics == ("error: example\n",)


def test_build_environment_is_stable_and_omits_secrets_and_target_dir() -> None:
    environment = {
        "RUSTFLAGS": "-Ctarget-cpu=generic",
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER": "clang",
        "CARGO_TARGET_DIR": "/tmp/not-an-input",
        "CARGO_REGISTRIES_CRATES_IO_TOKEN": "secret",
        "PATH": "/bin",
    }

    assert MODULE.build_environment(environment) == {
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER": "clang",
        "RUSTFLAGS": "-Ctarget-cpu=generic",
    }
    assert MODULE.json_fingerprint({"b": 2, "a": 1}) == MODULE.json_fingerprint(
        {"a": 1, "b": 2}
    )


def test_git_state_fingerprint_tracks_dirty_content(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "new.rs"
    source.write_text("one\n", encoding="utf-8")

    def fake_run(command, **_kwargs):
        operation = tuple(command[1:])
        if operation == ("rev-parse", "HEAD"):
            return SimpleNamespace(stdout="abc123\n")
        if operation[:2] == ("status", "--porcelain=v1"):
            return SimpleNamespace(stdout=b"?? new.rs\0")
        if operation[:2] == ("diff", "--binary"):
            return SimpleNamespace(stdout=b"")
        if operation[:2] == ("ls-files", "--others"):
            return SimpleNamespace(stdout=b"new.rs\0")
        raise AssertionError(command)

    monkeypatch.setattr(MODULE.subprocess, "run", fake_run)
    first = MODULE.git_state(tmp_path)
    source.write_text("two\n", encoding="utf-8")
    second = MODULE.git_state(tmp_path)

    assert first["revision"] == "abc123"
    assert first["dirty"] is True
    assert first["dirty_fingerprint_sha256"] != second["dirty_fingerprint_sha256"]


def test_render_report_contains_stable_comparison_metadata(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    measurement = MODULE.Measurement(
        scenario="cli",
        command=["cargo", "build"],
        target_dir=str(tmp_path),
        elapsed_seconds=1.0,
        user_cpu_seconds=2.0,
        system_cpu_seconds=3.0,
        peak_process_tree_rss_bytes=4,
        target_bytes=5,
        cargo_units=MODULE.CargoUnitCounts(fresh=6, rebuilt=7),
        target_was_empty=False,
        return_code=0,
    )
    monkeypatch.setattr(
        MODULE,
        "git_state",
        lambda _root: {
            "revision": "abc123",
            "dirty": True,
            "dirty_fingerprint_sha256": "dirty-hash",
        },
    )

    def fake_run(command, **_kwargs):
        if command[0] == "rustc":
            return SimpleNamespace(stdout="rustc 1.0\nhost: example\n")
        if command[0] == "cargo":
            return SimpleNamespace(stdout="cargo 1.0\n")
        raise AssertionError(command)

    monkeypatch.setattr(MODULE.subprocess, "run", fake_run)
    monkeypatch.setattr(MODULE.platform, "platform", lambda: "test-platform")
    monkeypatch.setattr(MODULE.platform, "machine", lambda: "test-machine")
    monkeypatch.setenv("RUSTFLAGS", "-Ctarget-cpu=generic")

    report = MODULE.render_report(tmp_path, measurement)

    assert report["schema_version"] == 2
    assert report["git_revision"] == "abc123"
    assert report["git_dirty"] is True
    assert report["build_environment"]["RUSTFLAGS"] == "-Ctarget-cpu=generic"
    assert len(report["build_fingerprint_sha256"]) == 64
    assert report["measurement"]["cargo_units"] == {
        "fresh": 6,
        "rebuilt": 7,
        "total": 13,
    }


def test_process_table_parser_normalizes_rss_to_bytes() -> None:
    assert MODULE.parse_process_table(" 10  1  4\n11 10 8\nheader noise\n") == {
        10: (1, 4 * 1024),
        11: (10, 8 * 1024),
    }


def test_parse_args_requires_positive_jobs_during_measurement(tmp_path: Path) -> None:
    args = MODULE.parse_args(
        ["workspace", "--target-dir", str(tmp_path), "--jobs", "0"]
    )
    with pytest.raises(ValueError, match="greater than zero"):
        MODULE.measure(tmp_path, args.scenario, tmp_path, args.jobs)


def test_measure_excludes_repeated_ps_sampler_cpu(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    class Process:
        pid = 4242

        def __init__(self) -> None:
            self._polls = iter((None, None, 0))

        def poll(self) -> int | None:
            return next(self._polls)

        def wait(self) -> int:
            return 0

    cpu_samples = iter(
        (
            (100.0, 50.0),
            (100.0, 50.0),
            (100.1, 50.05),
            (100.1, 50.05),
            (100.3, 50.15),
            (100.3, 50.15),
            (100.6, 50.3),
            (105.6, 52.3),
        )
    )
    rss_samples = iter((100, 300, 200))
    sleeps: list[float] = []
    monotonic = iter((10.0, 12.0))

    monkeypatch.setattr(MODULE.subprocess, "Popen", lambda *_args, **_kwargs: Process())
    monkeypatch.setattr(MODULE, "_child_cpu_seconds", lambda: next(cpu_samples))
    monkeypatch.setattr(
        MODULE, "process_tree_rss_bytes", lambda _pid: next(rss_samples)
    )
    monkeypatch.setattr(MODULE.time, "sleep", sleeps.append)
    monkeypatch.setattr(MODULE.time, "monotonic", lambda: next(monotonic))

    measurement = MODULE.measure(tmp_path, "data-model", tmp_path, None)

    assert measurement.user_cpu_seconds == pytest.approx(5.0)
    assert measurement.system_cpu_seconds == pytest.approx(2.0)
    assert measurement.peak_process_tree_rss_bytes == 300
    assert sleeps == [0.25, 0.25]


def test_measure_attempts_rss_sample_before_first_poll(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    class ImmediatelyCompleteProcess:
        pid = 8675

        @staticmethod
        def poll() -> int:
            return 0

        @staticmethod
        def wait() -> int:
            return 0

    cpu_samples = iter(((1.0, 2.0), (1.0, 2.0), (1.0, 2.0), (1.0, 2.0)))
    sampled_pids: list[int] = []
    sleeps: list[float] = []
    monotonic = iter((5.0, 5.01))

    monkeypatch.setattr(
        MODULE.subprocess,
        "Popen",
        lambda *_args, **_kwargs: ImmediatelyCompleteProcess(),
    )
    monkeypatch.setattr(MODULE, "_child_cpu_seconds", lambda: next(cpu_samples))
    monkeypatch.setattr(
        MODULE,
        "process_tree_rss_bytes",
        lambda pid: sampled_pids.append(pid) or 4096,
    )
    monkeypatch.setattr(MODULE.time, "sleep", sleeps.append)
    monkeypatch.setattr(MODULE.time, "monotonic", lambda: next(monotonic))

    measurement = MODULE.measure(tmp_path, "cli", tmp_path, None)

    assert sampled_pids == [ImmediatelyCompleteProcess.pid]
    assert measurement.peak_process_tree_rss_bytes == 4096
    assert sleeps == []


def test_measure_records_cargo_json_units_and_excludes_timings(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    target = tmp_path / "target"
    target.mkdir()

    class Process:
        pid = 1234

        @staticmethod
        def poll() -> int:
            return 0

        @staticmethod
        def wait() -> int:
            return 0

    def popen(_command, **kwargs):
        output = kwargs["stdout"]
        output.write(json.dumps({"reason": "compiler-artifact", "fresh": True}) + "\n")
        output.write(json.dumps({"reason": "compiler-artifact", "fresh": False}) + "\n")
        (target / "artifact").write_bytes(b"1234")
        timings = target / "cargo-timings"
        timings.mkdir()
        (timings / "cargo-timing.html").write_bytes(b"ignored")
        return Process()

    cpu_samples = iter(((0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (1.0, 1.0)))
    monotonic = iter((1.0, 2.0))
    monkeypatch.setattr(MODULE.subprocess, "Popen", popen)
    monkeypatch.setattr(MODULE, "_child_cpu_seconds", lambda: next(cpu_samples))
    monkeypatch.setattr(MODULE, "process_tree_rss_bytes", lambda _pid: 100)
    monkeypatch.setattr(MODULE.time, "monotonic", lambda: next(monotonic))

    measurement = MODULE.measure(tmp_path, "data-model", target, None)

    assert measurement.cargo_units == MODULE.CargoUnitCounts(fresh=1, rebuilt=1)
    assert measurement.target_bytes == 4
    assert measurement.target_was_empty is True
    assert measurement.command[-2:] == [
        "--message-format",
        "json-render-diagnostics",
    ]
