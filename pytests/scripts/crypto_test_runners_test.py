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


@pytest.mark.parametrize(
    ("records", "missing"),
    [
        ([], "SM2"),
        (["SM CLI `tongsuo` (Tongsuo) unavailable; skipping"], "SM2"),
        (["sm-interop-compared: SM3 OpenSSL (openssl)"], "SM2"),
        (["sm-interop-compared: SM2 OpenSSL (openssl)"], "SM3"),
        (
            [
                # libtest prints the test name first when it runs one thread.
                "test sm_cli_matrix::sm3 ... sm-interop-compared: SM3 OpenSSL (openssl)",
                "sm-interop-compared: SM2 OpenSSL (openssl)",
            ],
            None,
        ),
    ],
)
def test_sm_interop_matrix_requires_a_comparison(
    tmp_path: Path, records: list[str], missing: str | None
) -> None:
    """A run that compared no tool is not interoperability evidence."""

    output = tmp_path / "records"
    output.write_text("".join(f"{line}\n" for line in records) + "test result: ok. 2 passed\n")
    cargo = tmp_path / "cargo"
    cargo.write_text(f'#!/bin/sh\ntest "$RUST_TEST_NOCAPTURE" = 1 || exit 18\ncat "{output}"\n')
    cargo.chmod(0o700)
    result = subprocess.run(
        ["bash", ROOT / "scripts/sm_interop_matrix.sh"],
        env={**os.environ, "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}", "TMPDIR": str(tmp_path)},
        capture_output=True,
        text=True,
    )
    assert "test result: ok" in result.stdout
    assert sorted(path.name for path in tmp_path.iterdir()) == ["cargo", "records"]
    if missing is None:
        assert result.returncode == 0, result.stderr
        assert result.stdout.splitlines()[-1] == (
            "SM interop compared: SM2 OpenSSL (openssl);SM3 OpenSSL (openssl)"
        )
    else:
        assert result.returncode == 1
        assert f"no tool was compared for {missing}" in result.stderr


def test_sm_interop_records_match_the_rust_matrix() -> None:
    source = (CRATE / "tests/sm_cli_matrix.rs").read_text()
    assert '"sm-interop-compared: {algorithm} {} ({})"' in source
    for algorithm in ("SM2", "SM3"):
        assert source.count(f'report_compared("{algorithm}", &cli);') == 1
