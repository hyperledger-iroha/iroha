"""Prebuilt localnet deployments do not invoke the Rust toolchain."""

import os
from pathlib import Path
import shutil
import subprocess

import pytest


@pytest.mark.parametrize("no_build", [False, True])
def test_cargo_requirement_depends_on_build_mode(tmp_path, no_build):
    script = Path(__file__).resolve().parents[1] / "deploy_localnet.sh"
    for binary in ("dirname", "tr", "curl", "python3"):
        (tmp_path / binary).symlink_to(shutil.which(binary))
    missing = tmp_path / "missing-checkout"
    args = ["--no-build"] if no_build else []
    result = subprocess.run(
        [shutil.which("bash"), script, "--release", *args],
        env={
            **os.environ,
            "PATH": str(tmp_path),
            "IROHA_DIR": str(missing),
            "SKIP_TOOL_BUILD": "false",
        },
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 1
    if no_build:
        assert f"IROHA_DIR does not exist: {missing}" in result.stderr
    else:
        assert "Missing prerequisite: cargo" in result.stderr
