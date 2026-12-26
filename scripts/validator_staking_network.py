#!/usr/bin/env python3
"""Build and exercise all disposable validator staking networks in series.

Requires Python 3.11+, Unix, the workspace Rust toolchain and local TCP sockets.
Uses CARGO_TARGET_DIR or target/ by default. Checks each executable's file
identity before and after the scenarios. No external network or signer input
is needed. The separate gas asset case exercises signed pipeline gas charges.
The fee governance case enacts a retail price that no fresh ledger can charge
yet: scripts/validator_staking_ledger.py keeps a ledger through that notice.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

if __package__:
    from . import taira_release_check as native
else:
    import taira_release_check as native


HARNESS = "sumeragi_npos_committee_transition"
SCENARIOS = (
    ("unlisted observers and funded four-to-seven activation", (
        "eight_candidates_use_overlapping_nominations_to_expand_four_to_seven",
        "three_new_stakers_expand_four_to_seven_and_certify_the_successor",
    )),
    ("self-bond with a separate gas asset", (
        "staking_self_bond_charges_separate_gas_asset_and_preserves_custody_after_restart",
    )),
    ("fee governance and payments before activation", (
        "parliament_enacts_the_payout_lifecycle_then_a_noticed_retail_price_on_four_peers",
    )),
    ("slash and withdrawal", (
        "double_signing_voter_is_slashed_to_the_signed_sink_after_the_signed_delay",
    )),
    ("paid rotation, nomination, replacement and restart", (
        "complete_real_xor_committee_rotates_four_to_seven_to_four",
    )),
    ("retained committee and missing signer custody", (
        "five_candidates_freeze_exact_four_and_certify_retention_without_reroll",
        "overfull_pool_freezes_seven_then_missing_incumbent_custody_certifies_four_retained",
        "eleven_candidates_freeze_exact_seven_and_certify_retention_without_reroll",
        "complete_dkg_but_missing_target_custody_certifies_four_retained",
    )),
)


def require_clean_source(root: Path, commit: str, env: dict[str, str]) -> None:
    """Detect persistent checkout changes at each boundary of the serial run."""
    def git(*args: str) -> bytes:
        return subprocess.run(
            ["git", "-c", "core.fsmonitor=false", *args], cwd=root, env=env,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, check=True,
        ).stdout

    if git("rev-parse", "--show-toplevel") != os.fsencode(root) + b"\n":
        raise native.CheckError("staking runner must be in the selected Git worktree")
    if git("rev-parse", "--verify", "HEAD^{commit}") != commit.encode("ascii") + b"\n":
        raise native.CheckError(f"staking checkout differs from required commit {commit}")
    if git("status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignore-submodules=none"):
        raise native.CheckError(f"staking checkout must be clean at {commit}")


def build(root: Path, target: Path, kind: str, name: str, *features: str,
          commit_env: dict[str, str] | None = None, package: str = "irohad",
          local_release: bool = False, jobs: int = 1) -> str:
    """Use only the executable Cargo emitted for this invocation and target."""
    if kind == "test":
        args = ["test", "--no-run", "-p", "integration_tests", "--test", name]
        if local_release:
            args.extend(["--profile", "local-release"])
    else:
        args = ["build", "--profile", "local-release", "-p", package, "--bin", name, *features]
    command = [str(root / "scripts/cargo_fast.sh"), "--target-dir", str(target), "--jobs", str(jobs), "--",
               *args, "--locked", "--message-format=json-render-diagnostics"]
    result = subprocess.run(command, cwd=root, env=commit_env, stdout=subprocess.PIPE, text=True, check=True)
    matches = []
    for line in result.stdout.splitlines():
        if not line.startswith("{"):
            continue  # Wrapper progress
        event = json.loads(line)
        if (event.get("reason") == "compiler-artifact"
                and event["target"]["name"] == name
                and kind in event["target"]["kind"]
                and event["profile"]["test"] == (kind == "test")
                and event.get("executable")):
            if commit_env is not None:
                crate = root / ("integration_tests" if kind == "test" else
                                "crates/irohad/bins" if package == "irohad" else f"crates/{package}")
                source = crate / ("tests" if kind == "test" else "src/bin") / f"{name}.rs"
                executable = Path(event["executable"])
                if (event.get("manifest_path") != str(crate / "Cargo.toml")
                        or event["target"].get("src_path") != str(source)
                        or executable.resolve(strict=True) != executable
                        or not executable.is_relative_to(target)):
                    raise native.CheckError(f"unexpected Cargo source or output path for {name}")
            matches.append(event["executable"])
    if len(matches) != 1 or not os.path.isfile(matches[0]) or not os.access(matches[0], os.X_OK):
        raise native.CheckError(f"expected one executable for {name} from Cargo")
    return matches[0]


def require_unchanged(outputs: list[tuple[str, list[int]]]) -> None:
    """Reject a shared target that changed after any of the serial builds."""
    for executable, identity in outputs:
        if native.native_test_output_identity(os.stat(executable)) != identity:
            raise native.CheckError(f"executable changed after build: {executable}")


def executable_sha256(executable: str, identity: list[int]) -> str:
    """Read the same executable that Cargo emitted, checking the open file at both ends."""
    with open(executable, "rb") as stream:
        if native.native_test_output_identity(os.fstat(stream.fileno())) != identity:
            raise native.CheckError(f"executable changed before hashing: {executable}")
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if native.native_test_output_identity(os.fstat(stream.fileno())) != identity:
            raise native.CheckError(f"executable changed while hashing: {executable}")
    return digest


def run_networks(root: Path, target: Path, daemon: str, ceremony: str, broker: str, harness: str,
                 *, env: dict[str, str] | None = None) -> None:
    """Require each exact libtest result, including the final pass and skip counts."""
    # The broker rejects writable ancestors (including /tmp) and long socket paths.
    with tempfile.TemporaryDirectory(prefix=".vs-", dir=Path.home().resolve()) as scratch:
        env = (os.environ if env is None else env) | {
            "TEST_NETWORK_BIN_IROHAD": daemon,
            "TEST_NETWORK_BIN_IROHAD_TAIRA": ceremony,
            "TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER": broker,
            "IROHA_TEST_TARGET_DIR": str(target),
            "TEST_NETWORK_TMP_DIR": scratch,
            "IROHA_TEST_NETWORK_PERMIT_DIR": str(Path(scratch) / "permits"),
            "IROHA_TEST_SKIP_BUILD": "1",
            "IROHA_TEST_REQUIRE_NETWORK": "1",
            "IROHA_FAIL_ON_SANDBOX_SKIP": "1",
            "IROHA_TEST_SERIALIZE_NETWORKS": "1",
            "RUST_TEST_THREADS": "1",
            # The network tracing subscriber writes directly into libtest's
            # stdout, even between the test name and its verdict.
            "RUST_LOG": "off",
        }
        env.pop("RUST_TEST_NOCAPTURE", None)
        # Each case defines its own reproducible genesis and election inputs.
        env.pop("IROHA_TEST_NETWORK_BASE_SEED", None)
        native.run_stages(harness, root / "integration_tests", env, SCENARIOS, ())


def main() -> int:
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path, help="Cargo output directory for all builds",
                        default=Path(os.environ.get("CARGO_TARGET_DIR", root / "target")))
    parser.add_argument("--require-commit", metavar="SHA",
                        help="Require a clean checkout at this full lowercase Git SHA and report executable digests")
    args = parser.parse_args()
    target = args.target_dir.resolve()
    commit = args.require_commit
    env = None
    try:
        if commit is not None:
            if not re.fullmatch(r"[0-9a-f]{40}", commit):
                raise native.CheckError("--require-commit needs a full lowercase 40-digit Git SHA")
            env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
            env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_OPTIONAL_LOCKS="0",
                       GIT_NO_REPLACE_OBJECTS="1", GIT_NO_LAZY_FETCH="1", VERGEN_GIT_SHA=commit)
            if env.get("IROHA_GIT_COMMIT_HASH", commit) != commit:
                raise native.CheckError("IROHA_GIT_COMMIT_HASH conflicts with --require-commit")
            require_clean_source(root, commit, env)
        outputs = []
        digests = {}
        for kind, name, *features in (
            ("bin", "iroha3d"),
            ("bin", "iroha3d_taira"),
            ("bin", "iroha_test_runtime_provider_broker", "--features", "test-network-disposable-broker"),
            ("test", HARNESS),
        ):
            executable = build(root, target, kind, name, *features, commit_env=env)
            identity = native.native_test_output_identity(os.stat(executable))
            if commit is not None:
                if any(os.path.samefile(executable, path) for path, _ in outputs):
                    raise native.CheckError(f"reused Cargo executable for {name}")
                digests[name] = executable_sha256(executable, identity)
                require_clean_source(root, commit, env)
            outputs.append((executable, identity))
            require_unchanged(outputs)
        run_networks(root, target, *(executable for executable, _ in outputs), env=env)
        if commit is not None:
            require_clean_source(root, commit, env)
        require_unchanged(outputs)
        if commit is not None:
            print(f"[validator-staking] clean commit {commit}")
            for name, digest in digests.items():
                print(f"[validator-staking] {name} sha256 {digest}")
    except (native.CheckError, OSError, subprocess.CalledProcessError) as error:
        print(f"validator staking network check failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
