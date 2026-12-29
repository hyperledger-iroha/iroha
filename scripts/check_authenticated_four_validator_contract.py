#!/usr/bin/env python3
"""Validate the fixed authenticated four-validator release-suite contract.

This preflight is deliberately execution-free. It binds the four-validator,
DA/RBC, and zero-skip source contract to the fixed multi-command suite in
``run_authenticated_cargo.py``. Pending external-lock qualification records a
fail-closed report and exits before the suite adapter can start Cargo or a
network; qualified source records readiness for the authenticated suite step.
"""

from __future__ import annotations

import argparse
import ast
import hashlib
import json
import os
import stat
import sys
from pathlib import Path
from typing import Any, Sequence


SCHEMA_VERSION = 2
MAX_SOURCE_BYTES = 32 * 1024 * 1024
TESTS = (
    (
        "nexus_and_streaming",
        "nexus::autoscale_localnet::"
        "nexus_autoscale_four_peer_release_lifecycle_recreates_lane_"
        "and_rejects_stale_artifacts",
    ),
    (
        "nexus_and_streaming",
        "nexus::autoscale_localnet::"
        "nexus_autoscale_certified_merge_recovers_missing_sidecar_after_restart",
    ),
    (
        "nexus_and_streaming",
        "nexus::autoscale_localnet::"
        "nexus_autoscale_two_phase_drain_closes_certifies_then_retires_after_restart",
    ),
    (
        "native_amx_routing",
        "native_amx_rotating_validator_fault_soak_preserves_independent_participant_qcs",
    ),
)
SUITE_BUILD_COMMANDS = (
    ("cargo", "build", "--locked", "--release", "-p", "irohad", "--bin", "iroha3d"),
    ("cargo", "build", "--locked", "--release", "-p", "iroha_cli", "--bin", "iroha"),
    ("cargo", "build", "--locked", "--release", "-p", "iroha_kagami", "--bin", "kagami"),
    (
        "cargo", "test", "-j1", "--release", "--locked", "-p", "integration_tests",
        "--test", "nexus_and_streaming", "--no-run",
        "--message-format=json-render-diagnostics",
    ),
    (
        "cargo", "test", "-j1", "--release", "--locked", "-p", "integration_tests",
        "--test", "native_amx_routing", "--no-run",
        "--message-format=json-render-diagnostics",
    ),
)
SOURCE_PATHS = (
    "scripts/run_nexus_cross_dataspace_atomic_swap.sh",
    "scripts/run_sumeragi_v2_release_gates.sh",
    "scripts/run_ci_cargo.sh",
    "scripts/run_authenticated_cargo.py",
    "scripts/authenticated_four_validator_suite.py",
    "integration_tests/tests/nexus/autoscale_localnet.rs",
    "integration_tests/tests/native_amx_routing.rs",
    "integration_tests/tests/native_amx_routing/qualification_scenarios.rs",
)
QUALIFICATION_BLOCKER = "reviewed external Cargo.lock/cache qualification is unavailable"


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root (default: the root containing this script)",
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        help="optional external path for the fail-closed evidence report",
    )
    return parser


def _read_regular_file(path: Path) -> tuple[str, str]:
    """Read one bounded, singly linked, non-symlink UTF-8 source file."""

    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
    descriptor = os.open(path, flags)
    try:
        before = os.fstat(descriptor)
        if (
            not stat.S_ISREG(before.st_mode)
            or before.st_nlink != 1
            or before.st_size <= 0
            or before.st_size > MAX_SOURCE_BYTES
        ):
            raise ValueError(f"source must be a bounded singly linked regular file: {path}")
        payload = bytearray()
        while len(payload) <= MAX_SOURCE_BYTES:
            chunk = os.read(
                descriptor,
                min(1024 * 1024, MAX_SOURCE_BYTES + 1 - len(payload)),
            )
            if not chunk:
                break
            payload.extend(chunk)
        after = os.fstat(descriptor)
    finally:
        os.close(descriptor)
    identity_fields = (
        "st_dev",
        "st_ino",
        "st_mode",
        "st_nlink",
        "st_uid",
        "st_size",
        "st_mtime_ns",
        "st_ctime_ns",
    )
    if tuple(getattr(before, field) for field in identity_fields) != tuple(
        getattr(after, field) for field in identity_fields
    ):
        raise ValueError(f"source changed while it was read: {path}")
    if len(payload) != before.st_size or len(payload) > MAX_SOURCE_BYTES:
        raise ValueError(f"source length changed or exceeded its bound: {path}")
    path_metadata = os.stat(path, follow_symlinks=False)
    if tuple(getattr(after, field) for field in identity_fields) != tuple(
        getattr(path_metadata, field) for field in identity_fields
    ):
        raise ValueError(f"source path changed identity while it was read: {path}")
    try:
        text = bytes(payload).decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        raise ValueError(f"source is not strict UTF-8: {path}: {error}") from error
    return text, hashlib.sha256(payload).hexdigest()


def _require_once(errors: list[str], text: str, fragment: str, context: str) -> None:
    count = text.count(fragment)
    if count != 1:
        errors.append(f"{context} must contain exactly one {fragment!r}; found {count}")


def _require(errors: list[str], text: str, fragment: str, context: str) -> None:
    if fragment not in text:
        errors.append(f"{context} is missing {fragment!r}")


def _literal_assignment(text: str, name: str) -> Any:
    tree = ast.parse(text)
    matches = [
        node.value
        for node in tree.body
        if (
            isinstance(node, ast.AnnAssign)
            and isinstance(node.target, ast.Name)
            and node.target.id == name
        )
        or (
            isinstance(node, ast.Assign)
            and len(node.targets) == 1
            and isinstance(node.targets[0], ast.Name)
            and node.targets[0].id == name
        )
    ]
    if len(matches) != 1:
        raise ValueError(f"suite source must define one literal {name}")
    return ast.literal_eval(matches[0])


def validate_source_texts(sources: dict[str, str]) -> list[str]:
    """Return deterministic errors for any weakened four-validator contract."""

    errors: list[str] = []
    missing = sorted(set(SOURCE_PATHS) - set(sources))
    unexpected = sorted(set(sources) - set(SOURCE_PATHS))
    if missing:
        errors.append(f"missing contract sources: {', '.join(missing)}")
    if unexpected:
        errors.append(f"unexpected contract sources: {', '.join(unexpected)}")
    if missing or unexpected:
        return errors

    launcher = sources[SOURCE_PATHS[0]]
    release_runner = sources[SOURCE_PATHS[1]]
    adapter = sources[SOURCE_PATHS[2]]
    corridor = sources[SOURCE_PATHS[3]]
    suite = sources[SOURCE_PATHS[4]]
    autoscale = sources[SOURCE_PATHS[5]]
    native = sources[SOURCE_PATHS[6]]
    native_scenarios = sources[SOURCE_PATHS[7]]

    launcher_constants = (
        ("AUTOSCALE_FOUR_PEER_RELEASE_TEST", TESTS[0][1]),
        ("AUTOSCALE_RESTART_FOUR_PEER_RELEASE_TEST", TESTS[1][1]),
        ("AUTOSCALE_DRAIN_FOUR_PEER_RELEASE_TEST", TESTS[2][1]),
        ("NATIVE_AMX_FAULT_SOAK_TEST", TESTS[3][1]),
    )
    for name, test_name in launcher_constants:
        _require_once(
            errors,
            launcher,
            f'readonly {name}="{test_name}"',
            "legacy four-validator launcher",
        )
    for fragment in (
        'if [[ "$RUN_SCOPE" == "multilane-four-peer" && "$PROFILE" != "release" ]]',
        'ENV_VARS+=("IROHA_TEST_SKIP_BUILD=1")',
        'ENV_VARS+=("IROHA_TEST_ALLOW_REENTRANT_BUILD=0")',
        'ENV_VARS+=("IROHA_TEST_REQUIRE_NETWORK=1")',
        'ENV_VARS+=("IROHA_TEST_NETWORK_START_ATTEMPTS=1")',
        'CARGO_TEST_CMD+=("--locked" "--offline")',
        'if ((${#release_specs[@]} != 4)); then',
        'export IROHA_MULTILANE_RELEASE_MODE=1',
        'if ((passed_runs != 4)); then',
        'expected_runs 4 \\\n',
        'failed_runs 0 \\\n',
        'skipped_runs 0 \\\n',
        'native_grouped_pruning_evidence passed \\\n',
    ):
        _require(errors, launcher, fragment, "legacy four-validator launcher")

    four_peer_start = 'if [[ "$RUN_SCOPE" == "multilane-four-peer" ]]; then\n'
    four_peer_end = "\nLIST_CMD=(\n"
    if launcher.count(four_peer_start) != 1:
        errors.append("legacy launcher must contain one four-validator execution block")
        four_peer_block = ""
    else:
        suffix = launcher.split(four_peer_start, 1)[1]
        if suffix.count(four_peer_end) != 1:
            errors.append("legacy four-validator execution block has no exact boundary")
            four_peer_block = ""
        else:
            four_peer_block = suffix.split(four_peer_end, 1)[0]
    for target, test_name in TESTS:
        constant_name = next(
            name for name, value in launcher_constants if value == test_name
        )
        _require_once(
            errors,
            four_peer_block,
            f'"{target}|${{{constant_name}}}"',
            "ordered four-validator test inventory",
        )
    for fragment in (
        'run_cargo "${LIST_CMD[@]}"',
        'run_cargo "${LIST_CMD[@]}" --ignored',
        '--exact',
        '--show-output',
        'validate_exact_test_log "$test_name" "$run_log"',
        'validate_multilane_release_markers "$test_name" "$run_log"',
    ):
        _require(errors, four_peer_block, fragment, "zero-skip transcript validation")

    _require_once(
        errors,
        release_runner,
        "  IROHA_MULTILANE_FOUR_PEER_COMPLETION_PATH_FILE="
        '"$multilane_four_peer_completion_path_file" \\\n'
        "    bash scripts/run_nexus_cross_dataspace_atomic_swap.sh \\\n"
        "      --release \\\n"
        "      --capture \\\n"
        "      --test-threads 1 \\\n"
        "      --multilane-four-peer-release",
        "sealed release runner four-validator invocation",
    )
    for fragment in (
        "$'mode\\tmandatory-four-peer-multilane-release'",
        "$'expected_runs\\t4'",
        "$'passed_runs\\t4'",
        "$'failed_runs\\t0'",
        "$'skipped_runs\\t0'",
        "$'native_grouped_pruning_evidence\\tpassed'",
    ):
        _require(errors, release_runner, fragment, "sealed release completion validation")

    _require_once(errors, autoscale, "const TOTAL_PEERS: usize = 4;", "autoscale topology")
    for fragment in (".with_peers(TOTAL_PEERS)", ".with_npos_consensus()"):
        _require_once(errors, autoscale, fragment, "autoscale four-validator builder")
    for fragment in (
        "four-peer release lifecycle gate requires exactly {TOTAL_PEERS} peers",
        "certified merge recovery requires exactly {TOTAL_PEERS} peers",
        "two-phase drain regression requires exactly {TOTAL_PEERS} peers",
        "autonomous prepare QC omitted its DA/RBC availability certificate",
        "autonomous prepare QC omitted DA/RBC payload availability proof",
        "conflicting_ready_mask",
        "duplicate_inits",
    ):
        _require(errors, autoscale, fragment, "autoscale four-validator source")
    autoscale_test_prefixes = (
        f"#[test]\nfn {TESTS[0][1].rsplit('::', 1)[-1]}()\n",
        "#[test]\n#[allow(clippy::too_many_lines)]\n"
        f"fn {TESTS[1][1].rsplit('::', 1)[-1]}()",
        f"#[test]\nfn {TESTS[2][1].rsplit('::', 1)[-1]}()",
    )
    for fragment in autoscale_test_prefixes:
        _require_once(errors, autoscale, fragment, "non-ignored autoscale test inventory")

    _require_once(errors, native, "const PEERS: usize = 4;", "Native AMX topology")
    for fragment in (
        ".with_peers(PEERS)",
        ".with_auto_populated_trusted_peers()",
        ".with_npos_consensus()",
        ".set_da_proof_policies(Some(da_proof_policy_bundle()))",
    ):
        _require_once(errors, native, fragment, "Native AMX four-validator builder")
    for fragment in (
        "participant QCs should carry the 4-peer validator set",
        "fn multilane_release_gate_requested(context: &str) -> Result<bool>",
    ):
        _require(errors, native, fragment, "Native AMX four-validator source")
    native_name = TESTS[3][1]
    _require_once(
        errors,
        native,
        '#[tokio::test(flavor = "multi_thread", worker_threads = 4)]\n'
        f"async fn {native_name}()\n",
        "non-ignored Native AMX test entrypoint",
    )
    for fragment in (
        f"pub(super) async fn run_{native_name}",
        "if !multilane_release_gate_requested(context)?",
        "sandbox::start_network_async_or_skip(localnet_builder(), context)",
    ):
        _require(errors, native_scenarios, fragment, "Native AMX release scenario")
    for context, text in (
        ("autoscale four-validator source", autoscale),
        ("Native AMX four-validator source", native),
        ("Native AMX release scenario", native_scenarios),
    ):
        if "DevBypassDaAndRbcForZeroChain" in text:
            errors.append(f"{context} contains the forbidden DA/RBC bypass")

    for fragment in (
        'readonly IROHA_CI_CARGO_LOCK="${prepared_inputs}/Cargo.lock"',
        'suite_name=""',
        '[[ "$2" != "four-validator-release-v1" ]]',
        '[[ "$label" != "four_validator_release_v1" ]]',
        'runner_arguments+=(--target-session "$target_session" --suite "$suite_name")',
        'exec python3 scripts/run_authenticated_cargo.py "${runner_arguments[@]}" -- "$@"',
    ):
        _require(errors, adapter, fragment, "GitHub authenticated Cargo adapter")
    for fragment in (
        "import authenticated_four_validator_suite as four_validator",
        'parser.error("--suite does not accept a command tail")',
        'parser.error("--suite does not accept --pass-env")',
        'raise ValueError("command must contain exactly one literal cargo executable")',
        'raise ValueError("Cargo may be direct or exactly `mold --run cargo ...`")',
        'if os.path.lexists(root / "Cargo.lock"):',
        'raise ValueError("workspace Cargo.lock must be absent")',
        "profile.install_authenticated_lock(snapshot, authenticated_lock)",
        "four_validator.execute_suite(",
        "result = subprocess.run(command, cwd=snapshot, env=environment, check=False)",
    ):
        _require(errors, corridor, fragment, "authenticated external-lock corridor")
    for fragment in (
        'SUITE_NAME = "four-validator-release-v1"',
        'EVIDENCE_SCHEMA = "authenticated-four-validator-suite-v1"',
        '("cargo", "build", "--locked", "--release", "-p", "irohad", "--bin", "iroha3d")',
        '("cargo", "build", "--locked", "--release", "-p", "iroha_cli", "--bin", "iroha")',
        '("cargo", "build", "--locked", "--release", "-p", "iroha_kagami", "--bin", "kagami")',
        '"--message-format=json-render-diagnostics"',
        '"IROHA_TEST_REQUIRE_NETWORK": "1"',
        '"IROHA_TEST_SKIP_BUILD": "1"',
        '"IROHA_TEST_ALLOW_REENTRANT_BUILD": "0"',
        '"IROHA_MULTILANE_RELEASE_MODE": "1"',
        '"--list", "--format", "terse"',
        '"--list", "--ignored", "--format", "terse"',
        '"--exact", "--show-output"',
        '"--test-threads=1"',
        'evidence["passed_runs"] != 4',
        'evidence["failed_runs"] != 0',
        'evidence["skipped_runs"] != 0',
        "class ReceiptChain:",
        "returncode = process.wait()",
        '"IROHA_NATIVE_AMX_SOAK_ITERATIONS": "10"',
    ):
        _require(errors, suite, fragment, "fixed authenticated four-validator suite")
    for forbidden in ("os.kill", "process.kill", "process.terminate", "signal.SIG"):
        if forbidden in suite:
            errors.append(
                f"fixed authenticated four-validator suite must not signal children: {forbidden}"
            )
    if suite.count('"cargo", "test", "-j1", "--release", "--locked"') != 2:
        errors.append("fixed suite must contain exactly two no-run test builds")
    if suite.count("run_bounded_child(") != 3:
        errors.append("fixed suite must have one bounded child primitive and two call sites")
    try:
        if _literal_assignment(suite, "BUILD_COMMANDS") != SUITE_BUILD_COMMANDS:
            errors.append("fixed suite build inventory differs from the pinned five commands")
        if _literal_assignment(suite, "TESTS") != TESTS:
            errors.append("fixed suite test inventory differs from the pinned four tests")
        if _literal_assignment(suite, "PROGRAMS") != (
            ("iroha3d", "iroha3d"),
            ("iroha", "iroha"),
            ("kagami", "kagami"),
        ):
            errors.append("fixed suite program inventory differs from the pinned three programs")
    except (SyntaxError, ValueError) as error:
        errors.append(f"fixed suite literal inventory is invalid: {error}")

    return errors


def inspect_sources(root: Path) -> tuple[dict[str, str], dict[str, str]]:
    """Read and validate all files that define the pending contract."""

    root = root.resolve(strict=True)
    if not root.is_dir() or not (root / "Cargo.toml").is_file():
        raise ValueError("--root must be a Cargo workspace root")
    if os.path.lexists(root / "Cargo.lock"):
        raise ValueError("workspace Cargo.lock must be absent")
    sources: dict[str, str] = {}
    digests: dict[str, str] = {}
    for relative in SOURCE_PATHS:
        text, digest = _read_regular_file(root / relative)
        sources[relative] = text
        digests[relative] = digest
    errors = validate_source_texts(sources)
    if errors:
        raise ValueError("; ".join(errors))
    return sources, digests


def _qualification_state(root: Path) -> str:
    path = root / "ci" / "authenticated_cargo_lock.json"
    try:
        text, _ = _read_regular_file(path)
        payload = json.loads(text)
    except (OSError, ValueError, json.JSONDecodeError):
        return "invalid"
    if not isinstance(payload, dict):
        return "invalid"
    state = payload.get("qualification")
    if state == "pending":
        return "pending"
    if state != "qualified":
        return "invalid"
    script_directory = str(Path(__file__).resolve().parent)
    inserted = script_directory not in sys.path
    if inserted:
        sys.path.insert(0, script_directory)
    try:
        from run_authenticated_cargo import load_qualification

        load_qualification(path.resolve(strict=True))
    except (ImportError, OSError, ValueError):
        return "invalid"
    finally:
        if inserted:
            sys.path.remove(script_directory)
    return "qualified"


def _report(root: Path, digests: dict[str, str]) -> dict[str, Any]:
    qualification = _qualification_state(root)
    blockers: list[str] = []
    if qualification != "qualified":
        blockers.append(QUALIFICATION_BLOCKER)
    return {
        "blockers": blockers,
        "cargo_started": False,
        "network_started": False,
        "qualification": qualification,
        "suite": "four-validator-release-v1",
        "requirements": {
            "cargo_lock": "authenticated-external-only",
            "da_rbc": "required",
            "expected_runs": 4,
            "failed_runs": 0,
            "network_required": True,
            "passed_runs": 4,
            "skipped_runs": 0,
            "test_threads": 1,
            "validators": 4,
        },
        "schema_version": SCHEMA_VERSION,
        "source_sha256": dict(sorted(digests.items())),
        "status": "ready" if not blockers else "blocked",
        "tests": [
            {"target": target, "test": test_name} for target, test_name in TESTS
        ],
        "workspace_cargo_lock_present": False,
    }


def _write_report(path: Path, root: Path, report: dict[str, Any]) -> None:
    """Atomically write evidence outside the source tree without following links."""

    absolute = path.absolute()
    parent = absolute.parent.resolve(strict=True)
    destination = parent / absolute.name
    if not absolute.name or absolute.name in {".", ".."}:
        raise ValueError("--json-out must name one file in an existing directory")
    try:
        if os.path.commonpath((str(destination), str(root))) == str(root):
            raise ValueError("--json-out must be external to the source workspace")
    except ValueError as error:
        if str(error) == "--json-out must be external to the source workspace":
            raise
    if os.path.lexists(destination):
        raise ValueError("--json-out must not replace an existing path")
    temporary = parent / f".{absolute.name}.tmp.{os.getpid()}"
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_CLOEXEC", 0)
    descriptor = os.open(temporary, flags, 0o600)
    try:
        payload = (json.dumps(report, indent=2, sort_keys=True) + "\n").encode("utf-8")
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            if written <= 0:
                raise OSError("evidence write did not make progress")
            view = view[written:]
        os.fsync(descriptor)
    except BaseException:
        try:
            os.unlink(temporary)
        except OSError:
            pass
        raise
    finally:
        os.close(descriptor)
    try:
        # A same-directory hard-link publication is atomic and no-clobber. The
        # temporary name is retired immediately, leaving a single-link report.
        os.link(temporary, destination, follow_symlinks=False)
        os.unlink(temporary)
    except BaseException:
        try:
            os.unlink(temporary)
        except OSError:
            pass
        raise


def run(argv: Sequence[str] | None = None) -> int:
    """Publish source readiness or a pending-qualification blocker."""

    args = _parser().parse_args(argv)
    root = args.root.resolve(strict=True)
    try:
        _, digests = inspect_sources(root)
        report = _report(root, digests)
        if args.json_out is not None:
            _write_report(args.json_out, root, report)
        else:
            print(json.dumps(report, sort_keys=True, separators=(",", ":")))
        if report["status"] == "blocked":
            print(
                f"authenticated four-validator release gate blocked: {QUALIFICATION_BLOCKER}",
                file=sys.stderr,
            )
            return 1
        print("authenticated four-validator suite contract is ready")
        return 0
    except (OSError, ValueError) as error:
        print(f"authenticated four-validator contract is invalid: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(run())
