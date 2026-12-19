"""Check that the crypto smoke scripts still select live grouped tests."""

import os
import subprocess
import tomllib
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
CRATE = ROOT / "crates" / "iroha_crypto"


@pytest.mark.parametrize(
    ("script", "modules"),
    [
        ("ci_check_shielded_merkle.sh", ["merkle_shielded_vectors", "merkle_shielded_golden"]),
        ("sm_interop_matrix.sh", ["sm_cli_matrix"]),
    ],
)
def test_crypto_runner_selects_registered_modules(
    tmp_path: Path, script: str, modules: list[str]
) -> None:
    """A stale libtest filter can silently run zero tests."""

    cargo = tmp_path / "cargo"
    cargo.write_text('#!/bin/sh\nprintf "%s\\n" "$PWD" "$@"\nexit 17\n')
    cargo.chmod(0o700)
    result = subprocess.run(
        ["bash", ROOT / "scripts" / script, "--", "--nocapture"],
        cwd=tmp_path,
        env={**os.environ, "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}"},
        capture_output=True,
        text=True,
    )
    assert result.returncode == 17, result.stderr
    cwd, *args = result.stdout.splitlines()
    assert Path(cwd).samefile(ROOT)
    assert args[:4] == ["test", "--locked", "-p", "iroha_crypto"]
    assert args[-2:] == ["--", "--nocapture"]
    target = args[args.index("--test") + 1]
    manifest = tomllib.loads((CRATE / "Cargo.toml").read_text())
    group = next(test["path"] for test in manifest["test"] if test["name"] == target)
    source = (CRATE / group).read_text()
    for module in modules:
        assert f"mod {module};" in source
        assert args[-3] in f"{module}::"
    if "sm_cli_matrix" in modules:
        assert "sm" in args[args.index("--features") + 1].split(",")
