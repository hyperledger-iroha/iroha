"""Exercise production reflection enforcement across the canonical JVM modules."""

from pathlib import Path
import os
import shutil
import subprocess

import pytest


GUARD = Path(__file__).resolve().parents[1] / "check_kotlin_no_reflection.sh"


@pytest.mark.parametrize("module", ["core-jvm", "client-android", "kagemusha-wallet-android", "tools"])
@pytest.mark.parametrize("extension", ["kt", "java"])
@pytest.mark.parametrize("grep_only", [False, True])
def test_every_production_module_rejects_reflective_discovery(
    tmp_path: Path, module: str, extension: str, grep_only: bool
) -> None:
    subprocess.run(["git", "init", "--quiet", str(tmp_path)], check=True)
    bash = shutil.which("bash")
    assert bash is not None
    environment = os.environ.copy()
    if grep_only:
        commands = tmp_path / "commands"
        commands.mkdir()
        for name in ("git", "grep"):
            command = shutil.which(name)
            assert command is not None
            (commands / name).symlink_to(Path(command).resolve())
        environment["PATH"] = str(commands)

    source = tmp_path / "kotlin" / module / "src" / "main" / extension / f"Probe.{extension}"
    source.parent.mkdir(parents=True)
    source.write_text('Class.forName("example.Provider")\n', encoding="utf-8")
    rejected = subprocess.run(
        [bash, str(GUARD)], cwd=tmp_path, env=environment, capture_output=True, text=True,
    )
    assert rejected.returncode == 1
    assert "Reflection is forbidden" in rejected.stderr

    source.rename(source.with_suffix(".txt"))
    source.write_text("final class Probe {}\n", encoding="utf-8")
    accepted = subprocess.run(
        [bash, str(GUARD)], cwd=tmp_path, env=environment, capture_output=True, text=True,
    )
    assert accepted.returncode == 0, accepted.stdout + accepted.stderr


def test_missing_production_sources_cannot_report_success(tmp_path: Path) -> None:
    subprocess.run(["git", "init", "--quiet", str(tmp_path)], check=True)
    result = subprocess.run(["bash", str(GUARD)], cwd=tmp_path, capture_output=True, text=True)
    assert result.returncode == 1
    assert "production source roots are missing" in result.stderr


def test_scanner_failure_cannot_report_clean_sources(tmp_path: Path) -> None:
    subprocess.run(["git", "init", "--quiet", str(tmp_path)], check=True)
    source = tmp_path / "kotlin/tools/src/main/kotlin/Probe.kt"
    source.parent.mkdir(parents=True)
    source.write_text("fun value() = 1\n", encoding="utf-8")
    commands = tmp_path / "commands"
    commands.mkdir()
    scanner = commands / "rg"
    scanner.write_text("#!/bin/sh\nexit 2\n", encoding="utf-8")
    scanner.chmod(0o755)
    environment = dict(os.environ, PATH=str(commands) + os.pathsep + os.environ["PATH"])
    result = subprocess.run(
        ["bash", str(GUARD)], cwd=tmp_path, env=environment, capture_output=True, text=True,
    )
    assert result.returncode == 2
    assert "reflection scan failed" in result.stderr
    assert "reflection-free" not in result.stdout
