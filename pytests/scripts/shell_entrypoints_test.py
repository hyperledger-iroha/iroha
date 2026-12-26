"""Regression tests for maintained shell entrypoints."""

from __future__ import annotations

import base64
import os
import stat
import subprocess
from pathlib import Path

import pytest


REPO_ROOT = Path(__file__).resolve().parents[2]
SHELL_ENTRYPOINTS = (
    REPO_ROOT / "examples/ios/NoritoDemoXcode/Scripts/generate-keys.sh",
)


@pytest.mark.parametrize("script", SHELL_ENTRYPOINTS)
def test_shell_entrypoint_parses(script: Path) -> None:
    """Keep malformed here-documents and control-flow terminators out of scripts."""

    subprocess.run(["bash", "-n", str(script)], check=True)


def test_key_generator_help_does_not_invoke_cargo() -> None:
    """The iOS demo key helper should expose help without requiring the toolchain."""

    result = subprocess.run(
        ["bash", str(SHELL_ENTRYPOINTS[0]), "--help"],
        check=False,
        capture_output=True,
        text=True,
    )

    assert result.returncode == 0
    assert "Usage: generate-keys.sh <account-name>" in result.stdout


@pytest.fixture
def demo_env(tmp_path: Path) -> dict[str, str]:
    """Exercise the shell wrapper with synthetic records and no Rust build or real keys."""

    cargo = tmp_path / "cargo"
    cargo.write_text(
        """#!/usr/bin/env bash
set -eu
touch "$HOME/cargo-called"
[[ "$PWD" == "$EXPECTED_ROOT" && $# == 12 ]]
[[ "${*:1:11}" == 'run --locked -p iroha_kagami --bin kagami -- keys --algorithm ed25519 --out-dir' ]]
dest="${12}"
[[ "$dest" = /* ]]
echo "stub output should stay private"
[[ "$MODE" != failure ]] || exit 29
mkdir "$dest"
printf 'ed0120%064d\\n' 1 > "$dest/public.key"
case "$MODE" in
  missing) ;;
  truncated) printf '802620\\n' > "$dest/private.key" ;;
  wrong) cp "$dest/public.key" "$dest/private.key" ;;
  symlink) ln -s "$dest/public.key" "$dest/private.key" ;;
  *) printf '802620%064d\\n' 2 > "$dest/private.key" ;;
esac
""",
        encoding="utf-8",
    )
    cargo.chmod(0o700)
    return {
        "HOME": str(tmp_path),
        "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}",
        "EXPECTED_ROOT": str(REPO_ROOT.resolve()),
        "MODE": "success",
    }


def run_generator(env: dict[str, str], name: str) -> subprocess.CompletedProcess[str]:
    """Run outside the checkout and capture both output streams."""

    return subprocess.run(
        ["bash", str(SHELL_ENTRYPOINTS[0]), name],
        cwd=env["HOME"],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def test_demo_key_records_and_approval_inputs(
    tmp_path: Path, demo_env: dict[str, str]
) -> None:
    """The README converts the whole multihash into the demo's Base64 input."""

    result = run_generator(demo_env, "alice")
    assert result.returncode == 0, result.stderr
    dest = tmp_path / "Library/Application Support/NoritoDemoXcode/Keys/alice"
    assert stat.S_IMODE(dest.stat().st_mode) == 0o700
    private = dest / "private.key"
    assert stat.S_IMODE(private.stat().st_mode) == 0o600
    assert "stub output" not in result.stdout + result.stderr
    assert private.read_text().strip() not in result.stdout + result.stderr

    iroha = tmp_path / "iroha"
    iroha.write_text(
        """#!/usr/bin/env bash
set -eu
[[ "$*" == "tools address convert $(cat "$KEY_DIR_FOR_TEST/public.key") --network-prefix 42" ]]
echo test-account
""",
        encoding="utf-8",
    )
    iroha.chmod(0o700)
    readme = SHELL_ENTRYPOINTS[0].parents[1] / "README.md"
    section = readme.read_text(encoding="utf-8").split(
        "## Disposable wallet approval keys"
    )[1]
    commands = section.split("```bash")[1].split("```")[0]
    expected = base64.b64encode(bytes.fromhex(private.read_text())).decode("ascii")
    check_exports = """
[[ "$CONNECT_APPROVE_ACCOUNT_ID" == test-account ]]
[[ "$CONNECT_APPROVE_PRIVATE_KEY_B64" == "$EXPECTED" ]]
"""
    conversion = subprocess.run(
        ["bash", "-ec", commands + check_exports],
        env={
            **demo_env,
            "IROHA_NETWORK_PREFIX": "42",
            "KEY_DIR_FOR_TEST": str(dest),
            "EXPECTED": expected,
        },
        capture_output=True,
        check=False,
    )
    assert conversion.returncode == 0
    assert not conversion.stdout and not conversion.stderr


@pytest.mark.parametrize("name", ["", ".", "..", "../escape", "a/b", "--seed-hex", "a\nb"])
def test_demo_key_name_must_be_one_label(
    tmp_path: Path, demo_env: dict[str, str], name: str
) -> None:
    """Reject path traversal and option injection before invoking Cargo."""

    assert run_generator(demo_env, name).returncode != 0
    assert not (tmp_path / "cargo-called").exists()


def test_demo_keys_refuse_existing_paths_and_checkout(
    tmp_path: Path, demo_env: dict[str, str]
) -> None:
    """An occupied directory, a file and a dangling symlink must all survive."""

    parent = tmp_path / "demo"
    parent.mkdir()
    (parent / "alice").mkdir()
    record = parent / "alice/private.key"
    record.write_text("keep", encoding="ascii")
    (parent / "bob").write_text("keep", encoding="ascii")
    (parent / "carol").symlink_to(tmp_path / "absent")
    for name in ("alice", "bob", "carol"):
        assert run_generator({**demo_env, "OUTPUT_DIR": "demo"}, name).returncode != 0
    assert record.read_text() == "keep"
    assert (parent / "bob").read_text() == "keep"
    assert (parent / "carol").is_symlink()
    (tmp_path / "checkout").symlink_to(REPO_ROOT)
    assert run_generator({**demo_env, "OUTPUT_DIR": "checkout"}, "alice").returncode != 0
    assert not (tmp_path / "cargo-called").exists()


@pytest.mark.parametrize("mode", ["failure", "missing", "truncated", "wrong", "symlink"])
def test_demo_keys_refuse_failed_or_malformed_output(
    tmp_path: Path, demo_env: dict[str, str], mode: str
) -> None:
    """Never report success for incomplete output or turn stdout into a key file."""

    result = run_generator({**demo_env, "OUTPUT_DIR": "demo", "MODE": mode}, "alice")
    assert result.returncode != 0
    assert not result.stdout
    if mode == "failure":
        assert result.returncode == 29
        assert not (tmp_path / "demo/alice").exists()
