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
