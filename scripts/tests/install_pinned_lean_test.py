"""Check the Lean CI download retry policy and checksum boundary."""

from __future__ import annotations

import hashlib
import os
from pathlib import Path
import shutil
import subprocess

import pytest


INSTALL = Path(__file__).resolve().parents[2] / "ci/install_pinned_lean.sh"


@pytest.mark.skipif(
    not shutil.which("bash") or not shutil.which("sha256sum") or os.name == "nt",
    reason="the installer targets Linux runners",
)
@pytest.mark.parametrize("valid", [True, False])
def test_download_retries_gateway_errors_before_verifying_archive(tmp_path: Path, valid: bool) -> None:
    lean = tmp_path / "formal/lean"
    lean.mkdir(parents=True)
    (lean / "lean-toolchain").write_text("leanprover/lean4:v4.30.0\n")
    (lean / "lean-toolchain.sha256").write_text(hashlib.sha256(b"archive").hexdigest() + "\n")
    curl = tmp_path / "curl"
    curl.write_text(
        """#!/usr/bin/env bash
set -eu
retries=0
while (( $# )); do
    case "$1" in
        --retry) retries=$2; shift ;;
        --output) output=$2; shift ;;
    esac
    shift
done
# The first request receives HTTP 504. curl retries it only when opted in.
(( retries > 0 && retries <= 5 )) || exit 22
printf %s "$RESPONSE" > "$output"
"""
    )
    curl.chmod(0o755)
    tar = tmp_path / "tar"
    tar.write_text("#!/usr/bin/env bash\ntouch extracted\n")
    tar.chmod(0o755)
    result = subprocess.run(
        ["bash", str(INSTALL)],
        cwd=tmp_path,
        env={
            **os.environ,
            "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}",
            "RUNNER_TEMP": str(tmp_path),
            "GITHUB_PATH": str(tmp_path / "github-path"),
            "RESPONSE": "archive" if valid else "corrupt",
        },
        capture_output=True,
        text=True,
    )
    assert result.returncode == (0 if valid else 1), result.stderr
    assert (tmp_path / "extracted").exists() == valid
    assert (tmp_path / "github-path").exists() == valid
