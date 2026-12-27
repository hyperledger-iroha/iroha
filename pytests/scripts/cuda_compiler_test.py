"""Exercise the hosted CUDA toolchain setup without a compiler or network."""

import os
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[2]


def test_corrupt_cuda_download_stops_before_extraction_or_export(tmp_path):
    """A failed digest must leave both the extractor and job environment untouched."""
    for name, script in {
        "curl": 'while [ "$1" != "-o" ]; do shift; done\necho invalid > "$2"',
        "tar": 'touch "$RUNNER_TEMP/extracted"',
    }.items():
        executable = tmp_path / name
        executable.write_text("#!/bin/sh\nset -eu\n" + script + "\n")
        executable.chmod(0o755)
    result = subprocess.run(
        ["bash", ROOT / "ci/install_cuda_compiler.sh"],
        env={
            **os.environ,
            "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}",
            "RUNNER_TEMP": str(tmp_path),
            "GITHUB_ENV": str(tmp_path / "env"),
            "GITHUB_PATH": str(tmp_path / "path"),
        },
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode != 0
    assert "FAILED" in result.stdout
    for name in ("env", "path", "extracted"):
        assert not (tmp_path / name).exists()


def test_all_feature_jobs_use_supported_cuda_host_compiler(tmp_path):
    """Both CUDA jobs must use a supported host even when a newer GCC is installed."""
    from textwrap import dedent

    workflow = (ROOT / ".github/workflows/pr.yml").read_text()
    clippy = workflow.split("\n  clippy:\n", 1)[1].split("\n  doc:\n", 1)[0]
    doc = workflow.split("\n  doc:\n", 1)[1].split("\n  test:\n", 1)[0]
    for job in (clippy, doc):
        assert "runs-on: ubuntu-24.04" in job
        assert job.index("linux_build_deps") < job.index("cuda_compiler")
        assert "allow-unsupported-compiler" not in job

    setup = clippy.split("- &linux_build_deps", 1)[1].split("- &cuda_compiler", 1)[0]
    commands = dedent(setup.split("run: |\n", 1)[1]).strip()
    env_file = tmp_path / "env"
    result = subprocess.run(
        ["bash", "-eu", "-c", 'sudo() { echo "$@"; }\npkg-config() { echo "$@"; }\n' + commands],
        env={**os.environ, "GITHUB_ENV": str(env_file)},
        text=True,
        capture_output=True,
        check=True,
    )
    install = next(line for line in result.stdout.splitlines() if "apt-get install" in line)
    assert {"g++-13", "libasound2-dev", "pkg-config"} <= set(install.split())
    assert "--exists alsa" in result.stdout
    assert env_file.read_text().splitlines() == [
        "CXX=/usr/bin/g++-13",
        "IVM_CUDA_NVCC_EXTRA=-ccbin=/usr/bin/g++-13",
    ]
