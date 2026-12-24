"""Preserve SM OpenSSL smoke prerequisites, failures, skip refusal, and target selection."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

import pytest


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "sm_openssl_smoke.sh"
RUST_TESTS = REPO_ROOT / "crates" / "iroha_crypto" / "tests" / "sm_openssl_smoke.rs"
CASES = (
    "openssl_sm3_digest_matches_pure_rust",
    "canonical_sm2_verifies_with_openssl_preview_enabled",
    "openssl_sm4_gcm_roundtrip",
    "openssl_sm4_gcm_rejects_invalid_params",
    "openssl_sm4_ccm_roundtrip",
    "openssl_sm4_ccm_rejects_invalid_params",
)
SKIPS = re.findall(r'"(skipping [^"]+)"', RUST_TESTS.read_text(encoding="utf-8"))


def harness_output(cases: tuple[str, ...] = CASES) -> str:
    """Render what the Rust test harness prints on stdout for passing cases."""

    lines = [f"running {len(cases)} tests"]
    lines += [f"test sm_openssl_smoke::{case} ... ok" for case in cases]
    lines.append(f"test result: ok. {len(cases)} passed; 0 failed; 0 ignored; 0 measured")
    return "\n".join(lines) + "\n"


def run_smoke(
    tmp_path: Path,
    *,
    have_cargo: bool = True,
    have_pkg_config: bool = True,
    pkg_status: int = 0,
    check_status: int = 0,
    test_status: int = 0,
    stdout: str = harness_output(),
    stderr: str = "",
) -> tuple[subprocess.CompletedProcess[str], list[dict[str, object]]]:
    """Use isolated tool stubs; no real compiler or cryptographic backend executes."""

    bash = shutil.which("bash")
    assert bash
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    for name in ("dirname", "grep", "mktemp", "rm", "tee"):
        tool = shutil.which(name)
        assert tool, name
        (fake_bin / name).symlink_to(tool)
    scratch = tmp_path / "tmp"
    scratch.mkdir()
    log = tmp_path / "cargo.jsonl"
    if have_cargo:
        cargo = fake_bin / "cargo"
        cargo.write_text(
            f"#!{sys.executable}\n"
            "import json, os, sys\n"
            "with open(os.environ['SM_SMOKE_TEST_LOG'], 'a') as output:\n"
            "    output.write(json.dumps({'args': sys.argv[1:], 'rustflags': os.environ.get('RUSTFLAGS')}) + '\\n')\n"
            "assert sys.argv[1] in ('check', 'test')\n"
            "if sys.argv[1] == 'test':\n"
            "    sys.stderr.write(os.environ['SM_SMOKE_TEST_STDERR'])\n"
            "    sys.stdout.write(os.environ['SM_SMOKE_TEST_STDOUT'])\n"
            "raise SystemExit(int(os.environ['SM_SMOKE_TEST_' + sys.argv[1].upper() + '_STATUS']))\n",
            encoding="utf-8",
        )
        cargo.chmod(0o755)
    if have_pkg_config:
        pkg = fake_bin / "pkg-config"
        pkg.write_text(
            f"#!{sys.executable}\n"
            "import os, sys\n"
            "assert sys.argv[1:] == ['--exists', 'openssl >= 3.0.0']\n"
            "raise SystemExit(int(os.environ['SM_SMOKE_TEST_PKG_STATUS']))\n",
            encoding="utf-8",
        )
        pkg.chmod(0o755)
    env = os.environ.copy()
    env.update(
        PATH=str(fake_bin),
        RUSTFLAGS="--cfg sm_smoke_test",
        SM_SMOKE_TEST_LOG=str(log),
        SM_SMOKE_TEST_CHECK_STATUS=str(check_status),
        SM_SMOKE_TEST_TEST_STATUS=str(test_status),
        SM_SMOKE_TEST_PKG_STATUS=str(pkg_status),
        SM_SMOKE_TEST_STDOUT=stdout,
        SM_SMOKE_TEST_STDERR=stderr,
        TMPDIR=str(scratch),
    )
    result = subprocess.run(
        [bash, str(SCRIPT), "--offline"],
        env=env,
        check=False,
        capture_output=True,
        text=True,
    )
    assert not list(scratch.iterdir()), "the captured output must not outlive the run"
    calls = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
    return result, calls


@pytest.mark.parametrize(
    ("options", "status", "diagnostic"),
    [
        ({"have_cargo": False}, 1, "cargo not found"),
        ({"have_pkg_config": False}, 2, "pkg-config not found"),
        ({"pkg_status": 1}, 2, "development files not detected"),
    ],
)
def test_missing_prerequisites_never_report_success_or_run_cargo(
    tmp_path: Path, options: dict[str, object], status: int, diagnostic: str
) -> None:
    result, calls = run_smoke(tmp_path, **options)
    assert result.returncode == status
    assert diagnostic in result.stderr
    assert calls == []


def test_compiler_failure_stops_before_tests_with_original_status(tmp_path: Path) -> None:
    result, calls = run_smoke(tmp_path, check_status=17)
    assert result.returncode == 17
    assert [call["args"][0] for call in calls] == ["check"]


@pytest.mark.parametrize("test_status", [0, 19])
def test_group_target_preserves_test_status_arguments_and_rustflags(
    tmp_path: Path, test_status: int
) -> None:
    result, calls = run_smoke(tmp_path, test_status=test_status)
    assert result.returncode == test_status
    common = [
        "--locked",
        "--manifest-path",
        "crates/iroha_crypto/Cargo.toml",
        "--features",
        "sm sm-ffi-openssl",
    ]
    assert [call["args"] for call in calls] == [
        ["check", *common, "--offline"],
        [
            "test", *common,
            "--test", "iroha_crypto_group_01", "--offline",
            "sm_openssl_smoke::", "--", "--nocapture",
        ],
    ]
    assert [call["rustflags"] for call in calls] == ["--cfg sm_smoke_test"] * 2


def test_complete_run_names_every_compared_algorithm(tmp_path: Path) -> None:
    result, _ = run_smoke(tmp_path)
    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines()[-1] == (
        "SM OpenSSL smoke compared: SM3, SM4-GCM, SM4-CCM"
    )


def test_every_early_return_of_the_rust_tests_has_a_skip_line() -> None:
    source = RUST_TESTS.read_text(encoding="utf-8")
    # Only a skipped comparison uses a bare return in this file.
    assert len(SKIPS) == source.count("return;") == 11


@pytest.mark.parametrize("line", sorted(set(SKIPS)))
def test_a_skipped_comparison_is_not_evidence(tmp_path: Path, line: str) -> None:
    """The Rust test passes after the skip line; the script must still exit 2."""

    result, _ = run_smoke(tmp_path, stderr=line + "\n")
    assert result.returncode == 2
    assert line in result.stdout
    assert "SKIP: at least one comparison above was skipped" in result.stderr
    assert "smoke compared" not in result.stdout


@pytest.mark.parametrize("missing", [CASES[0], CASES[1], CASES[2], CASES[4]])
def test_a_comparison_that_did_not_run_is_an_error(tmp_path: Path, missing: str) -> None:
    cases = tuple(case for case in CASES if case != missing)
    result, _ = run_smoke(tmp_path, stdout=harness_output(cases))
    assert result.returncode == 1
    assert f"did not include {missing}" in result.stderr


def test_a_failed_comparison_keeps_its_status_over_a_skip(tmp_path: Path) -> None:
    result, _ = run_smoke(tmp_path, test_status=101, stderr=SKIPS[0] + "\n")
    assert result.returncode == 101
