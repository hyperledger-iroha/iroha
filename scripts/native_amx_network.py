#!/usr/bin/env python3
"""Run all paid native AMX network and recovery tests on disposable Linux or macOS roots."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import pwd
import subprocess
import sys
import tempfile

if __package__:
    from . import taira_release_check as native, validator_staking_network as network
else:
    import taira_release_check as native
    import validator_staking_network as network

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "integration_tests"
BINARIES = {
    "iroha3d": "TEST_NETWORK_BIN_IROHAD",
    "iroha3d_taira": "TEST_NETWORK_BIN_IROHAD_TAIRA",
    "iroha_test_runtime_provider_broker": "TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER",
    "iroha_test_amx_crash": "TEST_NETWORK_BIN_IROHAD_AMX_CRASH",
}
# Discover every helper and new case, but never let a missing module or Unix-only
# fixture turn a paid scenario into a zero-test success.
REQUIRED = {
    "core_api": (
        "child_runtime_admin::four_validators_activate_amx_and_axt_source_receipts_then_restart",
        "native_amx_network::autonomous_two_bank_paid_pvp_survives_all_root_restart_without_successor_traffic",
        "native_amx_network::autonomous_final_silent_bank_aborts_after_relay_restart_and_releases_original_escrow",
        "native_amx_network::read_roles::native_bank_read_role_revocation_preserves_debit_after_restart",
        "native_amx_network::refusal::revoked_before_signing_preserves_unsigned_prepare_until_exact_owner_regrant",
        "native_amx_network::refusal::bank_refusal_survives_quorum_loss_and_delayed_abort_after_owner_revocation",
        "native_amx_network::refusal::delayed::signed_vote_survives_queue_refusal_partition_and_first_prepare_lag",
        "native_amx_network::refusal::delayed::signed_prepare_survives_bank_queue_refusal_partition_and_certified_abort",
        "native_amx_network::crashes::after_plan",
        "native_amx_network::crashes::after_attempt_opened",
        "native_amx_network::crashes::after_build_started",
        "native_amx_network::crashes::after_unsigned_payload",
        "native_amx_network::crashes::after_signature",
        "native_amx_network::crashes::after_dispatch_intent",
        "native_amx_network::crashes::before_transport_acknowledgement",
        "native_amx_network::crashes::after_transport_acknowledgement",
        "native_amx_network::crashes::before_finalized_publication",
        "native_amx_network::crashes::after_finalized_publication",
    ),
    network.HARNESS: (
        "amx_rotation::original_epoch_zero_commit_releases_paid_escrow_after_real_four_seven_four_rotation_and_restart",
    ),
}


def run_networks(executables: dict[str, str], scratch: Path) -> None:
    """Check both harnesses before starting the first network, then require every exact verdict."""
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("IROHA_TEST_", "TEST_NETWORK_", "RUST_TEST_"))}
    env.update({variable: executables[name] for name, variable in BINARIES.items()})
    env.update(
        TEST_NETWORK_TMP_DIR=str(scratch), IROHA_TEST_NETWORK_PERMIT_DIR=str(scratch / "permits"),
        IROHA_TEST_NETWORK_PARALLELISM="3", IROHA_TEST_SKIP_BUILD="1",
        IROHA_TEST_REQUIRE_NETWORK="1", IROHA_FAIL_ON_SANDBOX_SKIP="1",
        # Keep the tracing subscriber out of libtest's verdict stream.
        RUST_LOG="off",
    )
    cases = []
    for target, required in REQUIRED.items():
        harness = executables[target]
        listing = native.native_test_listing(harness, FIXTURES, env, ())
        names = [line.removesuffix(": test") for line in listing.splitlines() if line.endswith(": test")]
        prefixes = ("native_amx_network::", "amx_rotation::", "amx_harness::", "status_poll::", "rotation_payments::")
        # The paid upgrade uses the independent child administrator harness.
        # Only explicitly named cases outside the AMX modules belong here.
        selected = [name for name in names if name in required or name.startswith(prefixes)]
        missing = set(required).difference(selected)
        if missing:
            raise native.CheckError(f"{target} missing required AMX cases: {sorted(missing)}")
        cases.extend((harness, name, len(names) - 1) for name in selected)

    failures = []
    for harness, name, filtered in cases:
        print(f"[native-amx] starting {name}", flush=True)
        result = subprocess.run(
            [harness, "--exact", name, "--include-ignored", "--test-threads=1", "--color", "never"],
            cwd=FIXTURES, env=env, stdin=subprocess.DEVNULL, text=True, capture_output=True,
            check=False, umask=0o077,
        )
        try:
            native.require_one_pass(name, result, filtered)
        except native.CheckError as error:
            failures.append(str(error))
        else:
            print(f"[native-amx] passed {name}", flush=True)
    if failures:
        raise native.CheckError("\n".join(failures))


def main(argv: list[str] | None = None) -> int:
    """Build the ordinary daemons separately from the two instrumented executables."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--local-release", action="store_true",
                        help="build both test harnesses in the daemons' local-release profile")
    parser.add_argument("--jobs", type=int, default=1,
                        help="parallel Cargo jobs per build (default 1). Network scenarios run serially.")
    args = parser.parse_args(argv)
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    executables = {}
    identities = []
    try:
        for name in (*BINARIES, *REQUIRED):
            features = ("--features", "test-network-disposable-broker") if name.startswith("iroha_test_") else ()
            kind = "test" if name in REQUIRED else "bin"
            print(f"[native-amx] building {name}", flush=True)
            path = network.build(ROOT, target, kind, name, *features, commit_env=dict(os.environ),
                                 local_release=args.local_release, jobs=args.jobs)
            executables[name] = path
            identities.append((path, native.native_test_output_identity(os.stat(path))))
        network.require_unchanged(identities)
        # The broker refuses shared writable ancestors and long Unix socket paths.
        home = Path(pwd.getpwuid(os.geteuid()).pw_dir).resolve()
        with tempfile.TemporaryDirectory(prefix=".amx-", dir=home) as scratch:
            run_networks(executables, Path(scratch))
        network.require_unchanged(identities)
    except (native.CheckError, OSError, subprocess.CalledProcessError) as error:
        print(f"native AMX network check failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
