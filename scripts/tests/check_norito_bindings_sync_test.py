"""Tests for scripts/check_norito_bindings_sync.py."""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

MODULE_PATH = Path(__file__).resolve().parents[1] / "check_norito_bindings_sync.py"
SPEC = importlib.util.spec_from_file_location("check_norito_bindings_sync", MODULE_PATH)
MODULE = importlib.util.module_from_spec(SPEC)
assert SPEC and SPEC.loader  # pragma: no cover - defensive
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def test_run_java_parity_checks_skips_without_jdk_outside_strict_mode(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.delenv("NORITO_JAVA_SKIP_TESTS", raising=False)
    monkeypatch.delenv("NORITO_JAVA_STRICT", raising=False)
    monkeypatch.delenv("CI", raising=False)
    monkeypatch.setattr(MODULE, "ensure_java_tool", lambda _tool: None)

    MODULE.run_java_parity_checks()

    stderr = capsys.readouterr().err
    assert "skipping JVM parity checks outside strict mode" in stderr


def test_run_java_parity_checks_fails_without_jdk_in_strict_mode(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("NORITO_JAVA_SKIP_TESTS", raising=False)
    monkeypatch.setenv("NORITO_JAVA_STRICT", "1")
    monkeypatch.delenv("CI", raising=False)
    monkeypatch.setattr(MODULE, "ensure_java_tool", lambda _tool: None)

    with pytest.raises(MODULE.CheckError, match="javac not found"):
        MODULE.run_java_parity_checks()


def test_java_checks_are_strict_when_ci_true(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("NORITO_JAVA_STRICT", raising=False)
    monkeypatch.setenv("CI", "true")

    assert MODULE.java_checks_are_strict() is True


def test_run_kotlin_parity_checks_skips_without_jdk_outside_strict_mode(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.delenv("NORITO_KOTLIN_SKIP_TESTS", raising=False)
    monkeypatch.delenv("NORITO_KOTLIN_STRICT", raising=False)
    monkeypatch.delenv("CI", raising=False)
    monkeypatch.setattr(MODULE, "ensure_java_tool", lambda _tool: None)

    MODULE.run_kotlin_parity_checks()

    stderr = capsys.readouterr().err
    assert "skipping Kotlin parity checks outside strict mode" in stderr


def test_run_kotlin_parity_checks_fails_without_jdk_in_strict_mode(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("NORITO_KOTLIN_SKIP_TESTS", raising=False)
    monkeypatch.setenv("NORITO_KOTLIN_STRICT", "1")
    monkeypatch.delenv("CI", raising=False)
    monkeypatch.setattr(MODULE, "ensure_java_tool", lambda _tool: None)

    with pytest.raises(MODULE.CheckError, match="javac not found"):
        MODULE.run_kotlin_parity_checks()


def test_update_flags_marks_kotlin_binding_changes() -> None:
    flags = MODULE.PathFlags()

    MODULE.update_flags(
        flags,
        "kotlin/core-jvm/src/main/java/org/hyperledger/iroha/sdk/norito/NoritoCodec.kt",
    )

    assert flags.kotlin_updated is True


def test_main_requires_kotlin_binding_updates_for_norito_changes(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setattr(MODULE, "determine_base_ref", lambda: "origin/main")
    monkeypatch.setattr(MODULE, "compute_merge_base", lambda _base_ref: "merge-base")
    monkeypatch.setattr(
        MODULE,
        "gather_flags",
        lambda _merge_base: MODULE.PathFlags(
            needs_reference_update=True,
            python_updated=True,
            java_updated=True,
            kotlin_updated=False,
        ),
    )

    assert MODULE.main() == 1

    stderr = capsys.readouterr().err
    assert "kotlin/core-jvm" in stderr


def test_kotlin_parity_uses_one_compiler_and_both_suites(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Serialize competing Cargo invocations without losing failures or tests."""
    import os
    import subprocess

    wrapper = tmp_path / "kotlin" / ("gradlew.bat" if os.name == "nt" else "gradlew")
    wrapper.parent.mkdir()
    wrapper.touch()
    monkeypatch.setattr(MODULE, "REPO_ROOT", tmp_path)
    monkeypatch.delenv("NORITO_KOTLIN_SKIP_TESTS", raising=False)
    monkeypatch.setattr(MODULE, "ensure_java_tool", lambda name: name)
    calls = []

    def check_invocation(args, *, cwd):
        calls.append(args)
        assert cwd == wrapper.parent
        assert args[:2] == [wrapper, ":core-jvm:test"]
        assert "--no-daemon" in args
        assert "--max-workers=1" in args
        assert "-Dorg.gradle.jvmargs=-Xmx2g" in args
        assert "-Pkotlin.compiler.execution.strategy=in-process" in args
        assert [args[i + 1] for i, arg in enumerate(args) if arg == "--tests"] == [
            "org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapterParityTest",
            "org.hyperledger.iroha.sdk.tx.norito.TransactionFixtureParityTest",
        ]
        if os.name == "posix":
            import fcntl

            with wrapper.open("rb") as competing:
                with pytest.raises(BlockingIOError):
                    fcntl.flock(competing, fcntl.LOCK_EX | fcntl.LOCK_NB)
        raise subprocess.CalledProcessError(1, args)

    monkeypatch.setattr(MODULE, "run_command", check_invocation)
    with pytest.raises(subprocess.CalledProcessError):
        MODULE.run_kotlin_parity_checks()
    assert len(calls) == 1
    if os.name == "posix":
        import fcntl

        with wrapper.open("rb") as subsequent:
            fcntl.flock(subsequent, fcntl.LOCK_EX | fcntl.LOCK_NB)
