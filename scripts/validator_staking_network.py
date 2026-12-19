#!/usr/bin/env python3
"""Build and exercise all six disposable validator staking networks in series.

Requires Python 3.11+, Unix, the workspace Rust toolchain and local TCP sockets.
Uses CARGO_TARGET_DIR or target/ by default. No external network or signer input
is needed. This diagnostic cannot establish funded monthly reward eligibility.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

if __package__:
    from . import taira_release_check as native
else:
    import taira_release_check as native


HARNESS = "sumeragi_npos_committee_transition"
SCENARIOS = (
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


def build(root: Path, target: Path, kind: str, name: str, *features: str) -> str:
    """Use only the executable Cargo emitted for this invocation and target."""
    if kind == "test":
        args = ["test", "--no-run", "-p", "integration_tests", "--test", name]
    else:
        args = ["build", "--profile", "local-release", "-p", "irohad", "--bin", name, *features]
    command = [str(root / "scripts/cargo_fast.sh"), "--target-dir", str(target), "--",
               *args, "--locked", "--message-format=json-render-diagnostics"]
    result = subprocess.run(command, cwd=root, stdout=subprocess.PIPE, text=True, check=True)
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
            matches.append(event["executable"])
    if len(matches) != 1 or not os.access(matches[0], os.X_OK):
        raise native.CheckError(f"expected one executable for {name} from Cargo")
    return matches[0]


def run_networks(root: Path, target: Path, daemon: str, ceremony: str, broker: str, harness: str) -> None:
    """Require each exact libtest result, including the final pass and skip counts."""
    # The broker rejects writable ancestors (including /tmp) and long socket paths.
    with tempfile.TemporaryDirectory(prefix=".vs-", dir=Path.home().resolve()) as scratch:
        env = os.environ | {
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
        }
        native.run_stages(harness, root / "integration_tests", env, SCENARIOS, ())


def main() -> int:
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path, help="Cargo output directory for all builds",
                        default=Path(os.environ.get("CARGO_TARGET_DIR", root / "target")))
    target = parser.parse_args().target_dir.resolve()
    try:
        daemon = build(root, target, "bin", "iroha3d")
        ceremony = build(root, target, "bin", "iroha3d_taira")
        broker = build(root, target, "bin", "iroha_test_runtime_provider_broker",
                       "--features", "test-network-disposable-broker")
        harness = build(root, target, "test", HARNESS)
        run_networks(root, target, daemon, ceremony, broker, harness)
    except (native.CheckError, OSError, subprocess.CalledProcessError) as error:
        print(f"validator staking network check failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
