"""Run a locked SoraCloud Cargo selection and require each filter to pass a test."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
PORTABLE_DISK_TESTS = [
    "soracloud_runtime::tests::build_inrou_user_data_projects_isolated_portable_block_mounts",
    "soracloud_runtime::tests::ensure_inrou_portable_root_disk_is_a_standalone_authenticated_copy",
    "soracloud_runtime::tests::ensure_inrou_portable_lease_disks_create_reusable_raw_images",
]
PORTABLE_BOOT = "soracloud_runtime::tests::inrou_portable_smoke_boots_debian_guest_and_serves_healthcheck"
INTEROP = "soracloud::tests::inrou_preseed_cli_client_interoperates_with_real_sorafs_node"
# ReleaseInputs::from_values in iroha_test_network owns admission, including
# rejection of partial contracts. Never replace its program selections.
RELEASE_INPUTS = {
    "IROHA_RELEASE_SOURCE_MANIFEST_SHA256",
    "IROHA_RELEASE_PREBUILT_MANIFEST_SHA256",
    "IROHA_RELEASE_CARGO_LOCK_SHA256",
}


def build_program(package: str, binary: str) -> Path:
    """Use the executable Cargo built, including custom target directories and triples."""
    result = subprocess.run(
        [
            "cargo", "build", "--locked", "-p", package, "--bin", binary,
            "--message-format=json-render-diagnostics",
        ],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    )
    executables = set()
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if (
            event.get("reason") == "compiler-artifact"
            and event["target"]["name"] == binary
            and "bin" in event["target"]["kind"]
            and event.get("executable")
        ):
            executables.add(Path(event["executable"]))
    if len(executables) != 1:
        raise ValueError(f"expected one {binary} executable in Cargo's build output")
    program = executables.pop().resolve(strict=True)
    if not program.is_file() or not os.access(program, os.X_OK):
        raise ValueError(f"not an executable {binary} program: {program}")
    print(f"Using {binary} from {program}", flush=True)
    return program


def verify_selection(output: str, filters: list[str], targets: int, *, exact: bool) -> None:
    """A zero Cargo exit code also covers empty selections and ignored tests."""
    passed = set()
    completed = 0
    for line in output.splitlines():
        if test := re.fullmatch(r"test (\S+)(?: - should panic)? \.\.\. ok", line):
            passed.add(test[1])
        elif summary := re.match(r"test result: ok\. (\d+) passed; 0 failed;", line):
            if not passed or int(summary[1]) != len(passed):
                raise ValueError(
                    f"expected passing tests in all {targets} targets, "
                    f"target {completed + 1} reported {summary[1]} passes for {len(passed)} names"
                )
            for name in filters:
                matched = name in passed if exact else any(name in test for test in passed)
                if not matched:
                    raise ValueError(f"no passing test matched required filter {name!r}")
            completed += 1
            passed.clear()
    if completed != targets or passed:
        raise ValueError(f"expected summaries for all {targets} targets, got {completed}")


def run_selection(
    cargo_args: list[str],
    filters: list[str],
    env: dict[str, str],
    *,
    exact: bool = False,
    ignored: bool = False,
) -> None:
    """Run one libtest selection and preserve diagnostics in its log."""
    # These profiles select either a lib per package or named test/bin targets.
    targets = cargo_args.count("-p") if "--lib" in cargo_args else (
        cargo_args.count("--test") + cargo_args.count("--bin")
    )
    if not targets:
        raise ValueError("missing explicit test target")
    command = [
        "cargo", "test", "--locked", *cargo_args, "--", "--format", "pretty", "--color", "never",
        *(["--ignored"] if ignored else []), *(["--exact"] if exact else []), *filters,
    ]
    print("Running", *command, flush=True)
    with subprocess.Popen(command, cwd=ROOT, env=env, stdout=subprocess.PIPE, text=True) as child:
        assert child.stdout is not None
        output = []
        for line in child.stdout:
            print(line, end="", flush=True)
            if line.startswith("test "):
                output.append(line)
        if code := child.wait():
            raise SystemExit(code)
    verify_selection("".join(output), filters, targets, exact=exact)


def run_portable_smoke(env: dict[str, str]) -> None:
    """Test the disk setup first and require a successful boot of the real guest."""
    for asset in ("KERNEL", "ROOTFS", "INITRD"):
        name = f"IROHA_INROU_PORTABLE_{asset}_IMAGE"
        value = env.get(name, "")
        if asset == "INITRD" and not value:
            continue
        if not Path(value).is_file():
            raise ValueError(
                f"{name} must point to an existing file. Prepare guest assets with "
                "python3 scripts/ci/prepare_inrou_portable_guest_assets.py --print-env"
            )
        # libtest changes its working directory to the daemon crate.
        env[name] = str(Path(value).absolute())
    daemon = ["-p", "irohad_lib", "--lib"]
    run_selection(daemon, PORTABLE_DISK_TESTS, env, exact=True)
    # TODO: Drive boot and attestation through a stock daemon supervisor.
    # libtest cannot arm the production self-exec dispatcher. Preserve the
    # real negative result until that host harness can prove a guest boot.
    print(
        "Disk checks passed. Guest boot still requires the stock iroha3d self-exec "
        "dispatcher, which the current libtest supervisor cannot arm.",
        flush=True,
    )
    run_selection(daemon, [PORTABLE_BOOT], env, exact=True, ignored=True)


def main(args: list[str]) -> None:
    """Run one selection from the readiness profile and preserve diagnostics in its log."""
    env = os.environ.copy()
    env.pop("LOG_FORMAT", None)
    env.pop("RUST_TEST_NOCAPTURE", None)
    if args == ["--portable-smoke"]:
        run_portable_smoke(env)
        return
    if args == ["--preseed-interop"]:
        env["IROHA_TEST_REAL_SORAFS_NODE"] = str(build_program("sorafs_node", "sorafs-node"))
        run_selection(["-p", "iroha_cli_lib", "--lib"], [INTEROP], env, exact=True, ignored=True)
        return

    split = args.index("--")
    cargo_args, filters = args[:split], args[split + 1:]
    if not filters or any(not name or name.startswith("-") for name in filters):
        raise ValueError("expected one or more test filters after --")
    network = "integration_tests" in cargo_args
    if network:
        # The shared sandbox helper otherwise returns Ok(()) on a socket restriction.
        env["IROHA_TEST_REQUIRE_NETWORK"] = "1"
        if RELEASE_INPUTS.isdisjoint(env):
            # Child builds are disabled under Cargo. Pin both programs even if
            # an older executable is already present in the target directory.
            env["TEST_NETWORK_BIN_IROHAD"] = str(build_program("irohad", "iroha3d"))
            env["TEST_NETWORK_BIN_IROHA"] = str(build_program("iroha_cli", "iroha"))
        else:
            print("Using test network release admission for iroha3d and iroha", flush=True)
    run_selection(cargo_args, filters, env, exact=network)


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"SoraCloud test gate failed: {error}")
