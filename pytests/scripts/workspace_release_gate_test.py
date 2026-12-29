"""Static and adversarial tests for the exact-SHA workspace release gate."""

from __future__ import annotations

import importlib.util
import json
import re
import sys
from collections.abc import Callable
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
RELEASE_WORKFLOW = ROOT / ".github" / "workflows" / "workspace_release.yml"
PR_WORKFLOW = ROOT / ".github" / "workflows" / "pr.yml"
PINNED_RUST = "1.93.1"
CHECKOUT_COMMIT = "11d5960a326750d5838078e36cf38b85af677262"
SETUP_RUST_TOOLCHAIN_COMMIT = "166cdcfd11aee3cb47222f9ddb555ce30ddb9659"
RUST_CACHE_COMMIT = "e18b497796c12c097a38f9edb9d0641fb99eee32"
CORRIDOR = "scripts/run_ci_cargo.sh"
RUN_CI_CARGO = ROOT / CORRIDOR
QUALIFICATION = ROOT / "ci" / "authenticated_cargo_lock.json"
COMPILE_UNIT_BASELINE = ROOT / "ci" / "compile_unit_baselines.json"
COMPILE_UNIT_GUARD_PATH = ROOT / "scripts" / "check_compile_unit_budget.py"
COMPILE_UNIT_GUARD_SPEC = importlib.util.spec_from_file_location(
    "workspace_release_compile_unit_guard", COMPILE_UNIT_GUARD_PATH
)
assert COMPILE_UNIT_GUARD_SPEC is not None
assert COMPILE_UNIT_GUARD_SPEC.loader is not None
COMPILE_UNIT_GUARD = importlib.util.module_from_spec(COMPILE_UNIT_GUARD_SPEC)
sys.modules[COMPILE_UNIT_GUARD_SPEC.name] = COMPILE_UNIT_GUARD
COMPILE_UNIT_GUARD_SPEC.loader.exec_module(COMPILE_UNIT_GUARD)
COMPILE_UNIT_ARTIFACT_IDENTITY = "cargo-package-target-features-profile-v3"
PAIRED_PROFILE_STATIC_TESTS = (
    "scripts/tests/run_paired_cargo_profiles_test.py",
    "scripts/tests/compare_cargo_profiles_test.py",
)
AUTHENTICATED_INPUT_STATIC_TESTS = (
    "scripts/tests/authenticated_source_identity_test.py",
    "scripts/tests/qualify_authenticated_fuzz_inputs_test.py",
    "scripts/tests/qualify_authenticated_sumeragi_formal_inputs_test.py",
    "scripts/tests/qualify_authenticated_nexus_pr_inputs_test.py",
    "scripts/tests/prepare_authenticated_nexus_pr_handoff_test.py",
    "scripts/tests/prepare_authenticated_formal_fuzz_handoff_test.py",
)
EXECUTION_DISABLED_STATIC_TESTS = (
    "scripts/tests/authenticated_exact_source_worker_test.py",
    "scripts/tests/authenticated_sumeragi_formal_plan_test.py",
    "scripts/tests/linux_isolation_contract_test.py",
    "scripts/tests/linux_isolation_source_contract_test.py",
)
WORKSPACE_RELEASE_PREFLIGHT_COMMAND = (
    "python3 -m pytest -q pytests/scripts/workspace_release_gate_test.py "
    "scripts/tests/run_authenticated_cargo_test.py "
    "scripts/tests/run_authenticated_cargo_windows_test.py "
    "scripts/tests/prepare_authenticated_cargo_inputs_test.py "
    "scripts/tests/qualify_authenticated_cargo_inputs_test.py "
    f"{EXECUTION_DISABLED_STATIC_TESTS[0]} "
    f"{EXECUTION_DISABLED_STATIC_TESTS[1]} "
    f"{EXECUTION_DISABLED_STATIC_TESTS[2]} "
    f"{EXECUTION_DISABLED_STATIC_TESTS[3]} "
    "scripts/tests/authenticated_source_identity_test.py "
    "scripts/tests/qualify_authenticated_fuzz_inputs_test.py "
    "scripts/tests/qualify_authenticated_sumeragi_formal_inputs_test.py "
    "scripts/tests/qualify_authenticated_nexus_pr_inputs_test.py "
    "scripts/tests/prepare_authenticated_nexus_pr_handoff_test.py "
    "scripts/tests/prepare_authenticated_formal_fuzz_handoff_test.py "
    "scripts/tests/qualify_compile_unit_baseline_test.py "
    f"{PAIRED_PROFILE_STATIC_TESTS[0]} "
    f"{PAIRED_PROFILE_STATIC_TESTS[1]} "
    "scripts/tests/run_authenticated_fuzz_test.py "
    "scripts/tests/authenticated_four_validator_suite_test.py "
    "scripts/tests/check_authenticated_four_validator_contract_test.py "
    "scripts/tests/check_prebuilt_binary_artifact_test.py"
)
WORKSPACE_RELEASE_PREFLIGHT_ERROR = (
    "format is missing required command: " + WORKSPACE_RELEASE_PREFLIGHT_COMMAND
)
SOURCE_OBJECTIVE_COMMAND = (
    "python3 scripts/check_source_file_budget.py --require-objective "
    "--json-out target/ci/source-objective.json"
)
SOURCE_OBJECTIVE_REPORT = "target/ci/source-objective.json"
SOURCE_OBJECTIVE_DOWNSTREAM_JOBS = (
    "compile_unit_budget",
    "release_protocol",
    "four_validator_protocol",
    "build",
    "doc",
    "test",
    "coverage",
    "clippy",
    "adversarial",
)
REQUIRED_NUMERIC_TEST_COMMANDS = (
    "cargo test --locked -p ivm --test ivm_group_06 numeric_",
    "cargo test --locked -p ivm --test ivm_group_01 abi_hash_versions::",
    "cargo test --locked -p ivm --test ivm_group_03 gas_schedule_hash",
    "cargo test --locked -p ivm --test ivm_group_05 "
    "kotodama_checked_arithmetic::",
    "cargo test --locked -p iroha_primitives "
    "randomized_decimal_arithmetic_matches_independent_rational_reference",
)
COMPILE_UNIT_PROFILE_COMMANDS = (
    f"{CORRIDOR} iroha_data_model_lib --profile -- \\ "
    "cargo build --locked -p iroha_data_model --lib",
    f"{CORRIDOR} irohad_iroha3d --profile -- \\ "
    "cargo build --locked -p irohad --bin iroha3d",
    f"{CORRIDOR} iroha_cli_iroha --profile -- \\ "
    "cargo build --locked -p iroha_cli --bin iroha",
    f"{CORRIDOR} workspace_release --profile -- \\ "
    "cargo build --locked --workspace --release",
)
COMPILE_UNIT_EVALUATOR = (
    "python3 scripts/check_compile_unit_budget.py \\ "
    "--baseline ci/compile_unit_baselines.json \\ "
    '--profile-report "$evidence_dir/iroha_data_model_lib.json" \\ '
    '--profile-report "$evidence_dir/irohad_iroha3d.json" \\ '
    '--profile-report "$evidence_dir/iroha_cli_iroha.json" \\ '
    '--profile-report "$evidence_dir/workspace_release.json" \\ '
    '--json-out "$evidence_dir/compile-unit-budget.json"'
)
RELEASE_PROTOCOL_COMMANDS = (
    f"{CORRIDOR} release-protocol-abi-syscalls -- \\ "
    "cargo test --locked -p ivm --test ivm_group_01 abi_syscall_list_golden::",
    f"{CORRIDOR} release-protocol-pointer-ids -- \\ "
    "cargo test --locked -p ivm --test ivm_group_06 pointer_type_ids_golden::",
    f"{CORRIDOR} release-protocol-abi-hash -- \\ "
    "cargo test --locked -p ivm --test ivm_group_01 abi_hash_versions::",
    f"{CORRIDOR} release-protocol-signed-block-wire -- \\ "
    "cargo test --locked -p iroha_data_model --test iroha_data_model_group_02 "
    "signed_block_wire",
    f"{CORRIDOR} release-protocol-cross-sdk-fixtures -- \\ "
    "cargo test --locked -p iroha_data_model --test iroha_data_model_group_02 \\ "
    "sumeragi_v2_cross_sdk_fixtures:: -- --test-threads=1",
    f"{CORRIDOR} release-protocol-cross-sdk-check -- \\ "
    "cargo run --locked -p iroha_data_model --features dev-tools \\ "
    "--bin sumeragi_v2_wire_fixtures -- --check",
    f"{CORRIDOR} release-protocol-kura-recovery -- \\ "
    "cargo test --locked -p iroha_core --lib \\ "
    "kura::tests -- --test-threads=1",
    f"{CORRIDOR} release-protocol-kura-lane-geometry -- \\ "
    "cargo test --locked -p iroha_core --lib \\ "
    "kura::lane_geometry::tests -- --test-threads=1",
    f"{CORRIDOR} release-protocol-sumeragi-recovery -- \\ "
    "cargo test --locked -p iroha_core --lib \\ "
    "sumeragi::v2_recovery::tests:: -- --test-threads=1",
    f"{CORRIDOR} release-protocol-sumeragi-lifecycle-recovery -- \\ "
    "cargo test --locked -p iroha_core --lib \\ "
    "sumeragi::v2_lifecycle_recovery::tests -- --test-threads=1",
)
RELEASE_PROTOCOL_DEPENDENTS = (
    "build",
    "doc",
    "test",
    "coverage",
    "clippy",
    "adversarial",
)
FOUR_VALIDATOR_DEPENDENTS = RELEASE_PROTOCOL_DEPENDENTS
FOUR_VALIDATOR_CONTRACT_COMMAND = (
    "python3 scripts/check_authenticated_four_validator_contract.py "
    '--root "$GITHUB_WORKSPACE" '
    '--json-out "$RUNNER_TEMP/iroha-four-validator-contract.json"'
)
FOUR_VALIDATOR_REPORT = "${{ runner.temp }}/iroha-four-validator-contract.json"
FOUR_VALIDATOR_SUITE_COMMAND = (
    f"{CORRIDOR} four_validator_release_v1 --suite four-validator-release-v1"
)
FOUR_VALIDATOR_EVIDENCE = (
    "${{ runner.temp }}/iroha-authenticated-cargo-evidence/"
    "four_validator_release_v1.json"
)
FOUR_VALIDATOR_TRANSCRIPTS = (
    "${{ runner.temp }}/iroha-authenticated-cargo-evidence/"
    "four_validator_release_v1-transcripts"
)
FOUR_VALIDATOR_JOB_CONDITION = (
    "if: >- ${{ always() && needs.format.result == 'success' && "
    "needs.compile_unit_budget.result == 'success' && "
    "needs.release_protocol.result == 'success' }}"
)
SPECIALIZED_FAIL_CLOSED_STEPS = {
    ("workspace_release.yml", "adversarial"): (
        "Validate pending authenticated nightly fuzz inputs",
        (
            "python3 scripts/run_authenticated_fuzz.py \\",
            '  --root "$GITHUB_WORKSPACE" \\',
            "  --qualification ci/authenticated_fuzz_inputs.json \\",
            '  --expected-source-commit "${{ github.sha }}" \\',
            '  --json-out "$RUNNER_TEMP/authenticated-fuzz-preflight.json"',
        ),
    ),
    ("pr.yml", "sumeragi_formal"): (
        "Validate pending authenticated Sumeragi formal inputs",
        (
            "python3 scripts/run_authenticated_sumeragi_formal.py \\",
            '  --root "$GITHUB_WORKSPACE" \\',
            "  --qualification ci/sumeragi_formal_qualification.json \\",
            '  --expected-source-commit "$GITHUB_SHA" \\',
            '  --json-out "$RUNNER_TEMP/sumeragi-formal-preflight.json"',
        ),
    ),
    ("pr.yml", "nexus_cross_dataspace_localnet"): (
        "Validate pending authenticated Nexus cross-dataspace inputs",
        (
            "python3 scripts/run_authenticated_nexus_pr.py \\",
            "  --suite cross-dataspace \\",
            '  --root "$GITHUB_WORKSPACE" \\',
            "  --qualification ci/nexus_pr_qualification.json \\",
            '  --expected-source-commit "$GITHUB_SHA" \\',
            '  --json-out "$RUNNER_TEMP/nexus-cross-dataspace-preflight.json"',
        ),
    ),
    ("pr.yml", "nexus_cross_lane_proofs"): (
        "Validate pending authenticated Nexus cross-lane inputs",
        (
            "python3 scripts/run_authenticated_nexus_pr.py \\",
            "  --suite cross-lane \\",
            '  --root "$GITHUB_WORKSPACE" \\',
            "  --qualification ci/nexus_pr_qualification.json \\",
            '  --expected-source-commit "$GITHUB_SHA" \\',
            '  --json-out "$RUNNER_TEMP/nexus-cross-lane-preflight.json"',
        ),
    ),
}


def _pending_qualification() -> dict[str, object]:
    """Return the only honest checked placeholder before operator review."""

    return {
        "cargo_cache": {
            "bundle": {"bytes": None, "sha256": None},
            "tree": {
                "bytes": None,
                "files": None,
                "records": None,
                "sha256": None,
            },
        },
        "cargo_lock": {"bytes": None, "sha256": None},
        "manifest_tree_sha256": None,
        "qualification": "pending",
        "required_rust_release": PINNED_RUST,
        "review": {"artifact_id": None, "reviewed_by": None},
        "schema_version": 1,
    }


def _assert_rigorously_qualified(payload: dict[str, object]) -> None:
    """Require the exact schema and concrete identities of a reviewed record."""

    assert set(payload) == {
        "cargo_cache",
        "cargo_lock",
        "manifest_tree_sha256",
        "qualification",
        "required_rust_release",
        "review",
        "schema_version",
    }
    assert payload["schema_version"] == 1
    assert payload["qualification"] == "qualified"
    assert payload["required_rust_release"] == PINNED_RUST

    cargo_cache = payload["cargo_cache"]
    assert isinstance(cargo_cache, dict)
    assert set(cargo_cache) == {"bundle", "tree"}
    bundle = cargo_cache["bundle"]
    tree = cargo_cache["tree"]
    assert isinstance(bundle, dict) and set(bundle) == {"bytes", "sha256"}
    assert type(bundle["bytes"]) is int and bundle["bytes"] > 0
    assert isinstance(bundle["sha256"], str)
    assert re.fullmatch(r"[0-9a-f]{64}", bundle["sha256"]) is not None
    assert isinstance(tree, dict) and set(tree) == {
        "bytes",
        "files",
        "records",
        "sha256",
    }
    assert all(type(tree[field]) is int and tree[field] > 0 for field in ("bytes", "files", "records"))
    assert tree["records"] >= tree["files"]
    assert isinstance(tree["sha256"], str)
    assert re.fullmatch(r"[0-9a-f]{64}", tree["sha256"]) is not None

    cargo_lock = payload["cargo_lock"]
    assert isinstance(cargo_lock, dict)
    assert set(cargo_lock) == {"bytes", "sha256"}
    assert type(cargo_lock["bytes"]) is int and cargo_lock["bytes"] > 0
    assert isinstance(cargo_lock["sha256"], str)
    assert re.fullmatch(r"[0-9a-f]{64}", cargo_lock["sha256"]) is not None

    manifest_tree_sha256 = payload["manifest_tree_sha256"]
    assert isinstance(manifest_tree_sha256, str)
    assert re.fullmatch(r"[0-9a-f]{64}", manifest_tree_sha256) is not None

    review = payload["review"]
    assert isinstance(review, dict)
    assert set(review) == {"artifact_id", "reviewed_by"}
    assert isinstance(review["artifact_id"], str)
    assert re.fullmatch(r"[1-9][0-9]{0,19}", review["artifact_id"])
    assert isinstance(review["reviewed_by"], str)
    assert review["reviewed_by"].strip()


def _job_block(workflow: str, name: str) -> str:
    """Return one top-level job block from a GitHub Actions workflow."""

    try:
        jobs = workflow.split("\njobs:\n", 1)[1]
    except IndexError:
        return ""
    match = re.search(
        rf"(?ms)^  {re.escape(name)}:\n(?P<body>.*?)(?=^  [a-zA-Z0-9_-]+:\n|\Z)",
        jobs,
    )
    return "" if match is None else match.group(0)


def _normalized(text: str) -> str:
    """Collapse YAML presentation whitespace for command assertions."""

    return " ".join(text.split())


def _named_step_block(job: str, name: str) -> str:
    """Return one named step, stopping before the next step in the job."""

    match = re.search(
        rf"(?ms)^      - name: {re.escape(name)}\n.*?(?=^      - |\Z)",
        job,
    )
    return "" if match is None else match.group(0)


def _expected_fail_closed_step(name: str, commands: tuple[str, ...]) -> str:
    """Render the only accepted unconditional blocker-step shape."""

    return "\n".join(
        (
            f"      - name: {name}",
            "        run: |",
            *(f"          {command}" for command in commands),
        )
    )


def _job_needs(job: str) -> set[str]:
    """Return the simple scalar or inline-list dependencies of one job."""

    match = re.search(r"(?m)^    needs:\s*(?P<value>[^\n]+)$", job)
    if match is None:
        return set()
    value = match.group("value").strip()
    if value.startswith("[") and value.endswith("]"):
        return {item.strip() for item in value[1:-1].split(",") if item.strip()}
    return {value}


def _replace_once(text: str, old: str, new: str) -> str:
    """Apply one deliberate mutation and fail if the fixture drifted."""

    assert text.count(old) >= 1, f"mutation source is absent: {old!r}"
    return text.replace(old, new, 1)


def _replace_once_in_job(
    workflow: str, job_name: str, old: str, new: str
) -> str:
    """Apply one deliberate mutation inside exactly one named workflow job."""

    job = _job_block(workflow, job_name)
    assert job, f"workflow job is absent: {job_name!r}"
    mutated_job = _replace_once(job, old, new)
    assert workflow.count(job) == 1, f"workflow job block is not unique: {job_name!r}"
    return workflow.replace(job, mutated_job, 1)


def _remove_job_need(workflow: str, job_name: str, dependency: str) -> str:
    """Remove one inline dependency from one named job."""

    job = _job_block(workflow, job_name)
    assert job, f"workflow job is absent: {job_name!r}"
    match = re.search(r"(?m)^    needs:\s*\[(?P<items>[^\n]+)\]$", job)
    assert match is not None, f"job does not use inline needs: {job_name!r}"
    items = [item.strip() for item in match.group("items").split(",")]
    assert dependency in items, f"job need is absent: {job_name!r} -> {dependency!r}"
    items.remove(dependency)
    replacement = "    needs: [" + ", ".join(items) + "]"
    mutated_job = job[: match.start()] + replacement + job[match.end() :]
    return workflow.replace(job, mutated_job, 1)


def _remove_job(workflow: str, job_name: str) -> str:
    """Remove exactly one named workflow job."""

    job = _job_block(workflow, job_name)
    assert job, f"workflow job is absent: {job_name!r}"
    return workflow.replace(job, "", 1)


def _move_source_objective_after_cargo(workflow: str) -> str:
    """Move the closeout check below the format job's first Cargo commands."""

    objective_step = (
        "      - name: Enforce the first-party Rust closeout objective\n"
        "        run: >-\n"
        "          python3 scripts/check_source_file_budget.py\n"
        "          --require-objective\n"
        "          --json-out target/ci/source-objective.json\n"
    )
    cargo_step = (
        "      - name: Verify locked metadata and workspace formatting\n"
        "        env:\n"
        "          IROHA_CI_ARTIFACT_TOKEN: ${{ github.token }}\n"
        "        run: |\n"
        "          scripts/run_ci_cargo.sh release-metadata -- \\\n"
        "            cargo metadata --locked --no-deps --format-version 1\n"
        "          scripts/run_ci_cargo.sh release-format -- cargo fmt --all -- --check\n"
    )
    without_objective = _replace_once(workflow, objective_step, "")
    return _replace_once(
        without_objective,
        cargo_step,
        cargo_step + objective_step,
    )


def _validate_release_workflow(workflow: str) -> list[str]:
    """Return deterministic errors for weakened release-workflow semantics."""

    errors: list[str] = []
    global_requirements = (
        (
            '  schedule:\n    - cron: "17 2 * * *"',
            "release workflow must run nightly",
        ),
        (
            '  push:\n    branches: [main]\n    tags: ["v*"]',
            "release workflow must run on main and v* pushes",
        ),
        ("  workflow_dispatch:\n", "release workflow must support manual runs"),
        ("  workflow_call:\n", "release workflow must support reusable calls"),
        (
            "permissions:\n  actions: read\n  contents: read",
            "release workflow must be read-only",
        ),
        (
            "group: workspace-release-${{ github.sha }}",
            "release concurrency must be scoped to the exact SHA",
        ),
        (
            "cancel-in-progress: false",
            "release evidence must not be cancelled by ref movement",
        ),
        (
            f"RUSTUP_TOOLCHAIN: {PINNED_RUST}",
            "release workflow must advertise the pinned Rust toolchain",
        ),
    )
    for marker, message in global_requirements:
        if marker not in workflow:
            errors.append(message)

    if re.search(r"(?m)^  pull_request:", workflow):
        errors.append("release workflow must not substitute PR state for release evidence")

    expected_runners = {
        "format": "runs-on: ubuntu-latest",
        "compile_unit_budget": "runs-on: [self-hosted, Linux, iroha2]",
        "release_protocol": "runs-on: [self-hosted, Linux, iroha2]",
        "build": "runs-on: [self-hosted, Linux, iroha2]",
        "doc": "runs-on: [self-hosted, Linux, iroha2]",
        "test": "runs-on: [self-hosted, Linux, iroha2]",
        "coverage": "runs-on: [self-hosted, Linux, iroha2]",
        "clippy": "runs-on: [self-hosted, Linux, iroha2]",
    }
    commands = {
        "format": (
            WORKSPACE_RELEASE_PREFLIGHT_COMMAND,
            SOURCE_OBJECTIVE_COMMAND,
            "name: workspace-release-source-objective",
            f"path: {SOURCE_OBJECTIVE_REPORT}",
            "if-no-files-found: error",
            f"{CORRIDOR} release-metadata -- \\ cargo metadata --locked --no-deps "
            "--format-version 1",
            f"{CORRIDOR} release-format -- cargo fmt --all -- --check",
        ),
        "compile_unit_budget": (
            'CARGO_INCREMENTAL: "0"',
            *COMPILE_UNIT_PROFILE_COMMANDS,
            COMPILE_UNIT_EVALUATOR,
            "if: always()",
            "name: workspace-release-compile-unit-evidence-${{ github.run_id }}-"
            "${{ github.run_attempt }}",
            "if-no-files-found: error",
        ),
        "release_protocol": (
            "timeout-minutes: 360",
            *RELEASE_PROTOCOL_COMMANDS,
            "if: always()",
            "name: workspace-release-protocol-cargo-evidence-${{ github.run_id }}-"
            "${{ github.run_attempt }}",
            "path: ${{ runner.temp }}/iroha-authenticated-cargo-evidence",
            "if-no-files-found: error",
        ),
        "build": (f"{CORRIDOR} release-build -- cargo build --locked --workspace",),
        "doc": (
            f"{CORRIDOR} release-doc -- cargo doc --locked --workspace --no-deps "
            "--all-features",
        ),
        "test": (
            f"{CORRIDOR} release-test -- cargo test --locked --workspace --no-fail-fast",
        ),
        "coverage": (
            f"{CORRIDOR} release-coverage-tests -- mold --run cargo llvm-cov nextest "
            "--workspace --locked --branch --no-report",
            f"{CORRIDOR} release-coverage-docs -- mold --run cargo llvm-cov --doc "
            "--locked --branch --no-report",
            f"{CORRIDOR} release-coverage-report -- \\ cargo llvm-cov report --locked "
            "--doctests \\ --ignore-filename-regex 'iroha_cli|iroha_torii' \\ --lcov "
            '--output-path "$RUNNER_TEMP/iroha-authenticated-cargo-target/lcov.info"',
            "uses: coverallsapp/github-action@648a8eb78e6d50909eff900e4ec85cab4524a45b",
        ),
        "clippy": (
            f"{CORRIDOR} release-clippy -- cargo clippy --locked --workspace "
            "--all-targets --all-features -- -D warnings",
        ),
    }
    exact_source_markers = (
        f"uses: actions/checkout@{CHECKOUT_COMMIT}",
        "fetch-depth: 1",
        "persist-credentials: false",
        "ref: ${{ github.sha }}",
        "EXPECTED_SHA: ${{ github.sha }}",
        "WORKFLOW_SHA: ${{ github.workflow_sha }}",
        'source_sha="$(git rev-parse "${EXPECTED_SHA}^{commit}")"',
        'test "$(git rev-parse HEAD)" = "$source_sha"',
        'test "$WORKFLOW_SHA" = "$source_sha"',
        'cache: "false"',
    )

    format_job = _job_block(workflow, "format")
    normalized_format = _normalized(format_job)
    for test_path in AUTHENTICATED_INPUT_STATIC_TESTS:
        if normalized_format.count(test_path) != 1:
            errors.append(
                "format must execute each authenticated-input static test "
                f"exactly once: {test_path}"
            )
    for test_path in EXECUTION_DISABLED_STATIC_TESTS:
        if normalized_format.count(test_path) != 1:
            errors.append(
                "format must execute each execution-disabled static test "
                f"exactly once: {test_path}"
            )
    objective_position = normalized_format.find(SOURCE_OBJECTIVE_COMMAND)
    cargo_position = normalized_format.find(f"{CORRIDOR} release-metadata ")
    if (
        objective_position < 0
        or cargo_position < 0
        or objective_position > cargo_position
    ):
        errors.append(
            "format must enforce the source objective before its first Cargo command"
        )

    for job_name in SOURCE_OBJECTIVE_DOWNSTREAM_JOBS:
        job = _job_block(workflow, job_name)
        if not job or not re.search(
            r"(?m)^    needs: (?:format|\[[^\]]*\bformat\b[^\]]*\])$", job
        ):
            errors.append(
                f"{job_name} must depend on the source-objective format preflight"
            )

    for job_name in RELEASE_PROTOCOL_DEPENDENTS:
        job = _job_block(workflow, job_name)
        needs = _job_needs(job)
        if "compile_unit_budget" not in needs:
            errors.append(f"{job_name} must depend on the compile-unit gate")
        if "release_protocol" not in needs:
            errors.append(f"{job_name} must depend on the release-protocol gate")
        if "four_validator_protocol" not in needs:
            errors.append(
                f"{job_name} must depend on the four-validator protocol gate"
            )

    release_protocol_job = _job_block(workflow, "release_protocol")
    if not {"format", "compile_unit_budget"}.issubset(
        _job_needs(release_protocol_job)
    ):
        errors.append(
            "release_protocol must depend on format and the compile-unit gate"
        )
    if "continue-on-error" in release_protocol_job:
        errors.append("release protocol gate must propagate Cargo failures")

    four_validator_job = _job_block(workflow, "four_validator_protocol")
    if not four_validator_job:
        errors.append("release workflow is missing the four_validator_protocol job")
    else:
        if FOUR_VALIDATOR_JOB_CONDITION not in _normalized(four_validator_job):
            errors.append(
                "four_validator_protocol must run only after every prerequisite succeeds"
            )
        four_validator_needs = _job_needs(four_validator_job)
        if not {"format", "compile_unit_budget", "release_protocol"}.issubset(
            four_validator_needs
        ):
            errors.append(
                "four_validator_protocol must follow format, compile-unit, and "
                "release-protocol gates"
            )
        normalized_four_validator = _normalized(four_validator_job)
        four_validator_requirements = (
            "name: Authenticated four-validator release suite",
            "runs-on: [self-hosted, Linux, iroha2]",
            "container: image: hyperledger/iroha2-ci:nightly-2025-05-08",
            "timeout-minutes: 360",
            f"uses: actions/checkout@{CHECKOUT_COMMIT}",
            "fetch-depth: 1",
            "persist-credentials: false",
            "ref: ${{ github.sha }}",
            "EXPECTED_SHA: ${{ github.sha }}",
            "WORKFLOW_SHA: ${{ github.workflow_sha }}",
            'source_sha="$(git rev-parse "${EXPECTED_SHA}^{commit}")"',
            'test "$(git rev-parse HEAD)" = "$source_sha"',
            'test "$WORKFLOW_SHA" = "$source_sha"',
            "uses: actions/setup-python@a26af69be951a213d495a4c3e4e4022e16d87065",
            'python-version: "3.11"',
            "uses: actions-rust-lang/setup-rust-toolchain@"
            "166cdcfd11aee3cb47222f9ddb555ce30ddb9659",
            'cache: "false"',
            "toolchain: 1.93.1",
            "IROHA_CI_ARTIFACT_TOKEN: ${{ github.token }}",
            FOUR_VALIDATOR_CONTRACT_COMMAND,
            FOUR_VALIDATOR_SUITE_COMMAND,
            "if: always()",
            "uses: actions/upload-artifact@"
            "ea165f8d65b6e75b540449e92b4886f43607fa02",
            "name: workspace-release-four-validator-evidence-"
            "${{ github.run_id }}-${{ github.run_attempt }}",
            "path: |",
            FOUR_VALIDATOR_REPORT,
            FOUR_VALIDATOR_EVIDENCE,
            FOUR_VALIDATOR_TRANSCRIPTS,
            "if-no-files-found: error",
            "retention-days: 30",
        )
        for requirement in four_validator_requirements:
            if requirement not in normalized_four_validator:
                errors.append(
                    "four_validator_protocol is missing required behavior: "
                    f"{requirement}"
                )
        if "continue-on-error" in four_validator_job:
            errors.append(
                "four-validator suite must propagate qualification or runtime failures"
            )
        for forbidden in (
            "run_nexus_cross_dataspace_atomic_swap.sh",
            "run_sumeragi_v2_release_gates.sh",
        ):
            if forbidden in normalized_four_validator:
                errors.append(
                    "four_validator_protocol must not bypass its fixed suite: "
                    f"{forbidden}"
                )
        if re.search(r"(?i)(?:^|\s)cargo(?:\s|$)", normalized_four_validator):
            errors.append(
                "four_validator_protocol must not run a direct Cargo command"
            )

    compile_unit_job = _job_block(workflow, "compile_unit_budget")
    if "continue-on-error" in compile_unit_job:
        errors.append("release compile-unit gate must propagate a pending baseline")

    for job_name, runner in expected_runners.items():
        job = _job_block(workflow, job_name)
        if not job:
            errors.append(f"release workflow is missing the {job_name} job")
            continue
        if runner not in job:
            errors.append(f"{job_name} must use its production CI runner class")
        for marker in exact_source_markers:
            if marker not in job:
                errors.append(f"{job_name} must verify the exact workflow SHA: {marker}")
        if (
            "uses: actions-rust-lang/setup-rust-toolchain@"
            f"{SETUP_RUST_TOOLCHAIN_COMMIT}"
        ) not in job:
            errors.append(
                f"{job_name} must install the managed Rust toolchain from the reviewed commit"
            )
        if f"toolchain: {PINNED_RUST}" not in job:
            errors.append(f"{job_name} must pin Rust {PINNED_RUST}")

        normalized_job = _normalized(job)
        for command in commands[job_name]:
            if command not in normalized_job:
                errors.append(f"{job_name} is missing required command: {command}")

    return errors


def _validate_pr_parity(workflow: str) -> list[str]:
    """Return errors when affected PR routing can silently weaken validation."""

    errors: list[str] = []
    if "paths-ignore:" not in workflow or "paths_ignore:" in workflow:
        errors.append("PR workflow must use the valid paths-ignore trigger key")
    docs_job = _job_block(workflow, "kotodama_docs")
    if (
        "python3 -m pytest -q pytests/scripts/workspace_release_gate_test.py"
        not in _normalized(docs_job)
    ):
        errors.append("PR workflow must execute the workspace release semantics guard")

    formal_job = _job_block(workflow, "sumeragi_formal")
    normalized_formal = _normalized(formal_job)
    formal_requirements = (
        f"uses: actions/checkout@{CHECKOUT_COMMIT}",
        "fetch-depth: 1",
        "persist-credentials: false",
        "ref: ${{ github.sha }}",
        "EXPECTED_SHA: ${{ github.sha }}",
        "WORKFLOW_SHA: ${{ github.workflow_sha }}",
        'source_sha="$(git rev-parse "${EXPECTED_SHA}^{commit}")"',
        'test "$(git rev-parse HEAD)" = "$source_sha"',
        'test "$WORKFLOW_SHA" = "$source_sha"',
        'test -z "$(git status --porcelain=v1 --untracked-files=all)"',
        "python3 scripts/run_authenticated_sumeragi_formal.py",
        "--qualification ci/sumeragi_formal_qualification.json",
        '--expected-source-commit "$GITHUB_SHA"',
        '--json-out "$RUNNER_TEMP/sumeragi-formal-preflight.json"',
        "if: always()",
        "uses: actions/upload-artifact@"
        "ea165f8d65b6e75b540449e92b4886f43607fa02",
        "name: sumeragi-v2-formal-preflight-${{ github.run_id }}-"
        "${{ github.run_attempt }}",
        "path: ${{ runner.temp }}/sumeragi-formal-preflight.json",
        "if-no-files-found: error",
        "retention-days: 30",
    )
    if not formal_job:
        errors.append("PR workflow is missing the authenticated Sumeragi formal preflight")
    else:
        for requirement in formal_requirements:
            if requirement not in normalized_formal:
                errors.append(
                    "PR formal preflight is missing required behavior: " + requirement
                )
        for forbidden in (
            "actions/setup-java",
            "actions/cache",
            "install_sumeragi_v2_tlapm.sh",
            "install_sumeragi_v2_tla2tools.sh",
            "install_apalache.sh",
            "install_sumeragi_v2_verus.sh",
            "check_sumeragi_formal.sh",
            "run_sumeragi_v2_formal_release.sh",
            "continue-on-error",
        ):
            if forbidden in formal_job:
                errors.append(
                    "PR formal preflight must not resolve or execute formal tools: "
                    + forbidden
                )

    classifier_job = _job_block(workflow, "rust_changes")
    if not classifier_job:
        errors.append("PR workflow is missing the Rust lane classifier")
    else:
        normalized_classifier = _normalized(classifier_job)
        classifier_requirements = (
            "fetch-depth: 0",
            "python3 scripts/rust_ci.py validate",
            "python3 -m pytest -q pytests/scripts/rust_ci_test.py",
            "pytests/scripts/check_cargo_feature_hygiene_test.py",
            "pytests/scripts/check_workspace_target_inventory_test.py",
            *PAIRED_PROFILE_STATIC_TESTS,
            "scripts/tests/check_source_file_budget_test.py",
            "scripts/tests/check_compile_unit_budget_test.py",
            "scripts/tests/check_ivm_kotodama_state_map_assets_test.py",
            "scripts/tests/check_ivm_kotodama_integration_assets_test.py",
            "scripts/tests/check_kotodama_source_registries_test.py",
            "scripts/tests/check_cli_soracloud_asset_migration_test.py",
            "scripts/tests/check_iroha_client_test_registry_test.py",
            "scripts/tests/check_connect_bridge_logical_registry_test.py",
            "scripts/tests/check_core_sorafs_logical_registry_test.py",
            "pytests/scripts/check_bfv_test_registry_test.py",
            "scripts/tests/check_core_query_logical_registry_test.py",
            "scripts/tests/check_iroha_config_user_logical_registry_test.py",
            "scripts/tests/check_cli_sorafs_logical_registry_test.py",
            "scripts/tests/check_block_logical_registry_test.py",
            "scripts/tests/check_torii_soracloud_logical_registry_test.py",
            "scripts/tests/check_torii_sorafs_api_logical_registry_test.py",
            "scripts/tests/check_sorafs_orchestrator_cli_logical_registry_test.py",
            "scripts/tests/check_irohad_main_logical_registry_test.py",
            "scripts/tests/check_core_domain_logical_registry_test.py",
            "scripts/tests/check_sorafs_reputation_runtime_logical_registry_test.py",
            "scripts/tests/check_kura_logical_registry_test.py",
            "scripts/tests/check_sumeragi_localnet_logical_registry_test.py",
            "scripts/tests/check_core_soracloud_logical_registry_test.py",
            "scripts/tests/check_torii_routing_logical_registry_test.py",
            "scripts/tests/check_sumeragi_v2_logical_registries_test.py",
            "scripts/tests/check_xtask_sorafs_consolidation_test.py",
            "scripts/tests/check_current_aware_helper_tranche_test.py",
            "scripts/tests/check_note_stark_constraint_consolidation_test.py",
            "scripts/tests/check_zk_current_aware_consolidation_test.py",
            "scripts/tests/check_exact_assertion_rows_test.py",
            "scripts/tests/check_sumeragi_v2_core_test_consolidation_test.py",
            "scripts/tests/check_runtime_provider_broker_alias_consolidation_test.py",
            "scripts/tests/check_izanami_chaos_consolidation_test.py",
            "scripts/tests/check_data_model_soracloud_proof_catalog_test.py",
            "scripts/tests/check_sorafs_chunk_store_cli_consolidation_test.py",
            "scripts/tests/run_authenticated_cargo_test.py",
            *EXECUTION_DISABLED_STATIC_TESTS,
            "scripts/tests/authenticated_source_identity_test.py",
            "scripts/tests/qualify_authenticated_fuzz_inputs_test.py",
            "scripts/tests/qualify_authenticated_sumeragi_formal_inputs_test.py",
            "scripts/tests/qualify_authenticated_nexus_pr_inputs_test.py",
            "scripts/tests/prepare_authenticated_nexus_pr_handoff_test.py",
            "scripts/tests/prepare_authenticated_formal_fuzz_handoff_test.py",
            "scripts/tests/run_authenticated_sumeragi_formal_test.py",
            "scripts/tests/run_authenticated_nexus_pr_test.py",
            "scripts/tests/check_generated_artifacts_test.py",
            "python3 scripts/check_cargo_feature_hygiene.py",
            "python3 scripts/check_workspace_target_inventory.py",
            SOURCE_OBJECTIVE_COMMAND,
            "python3 scripts/check_ivm_kotodama_state_map_assets.py",
            "python3 scripts/check_ivm_kotodama_integration_assets.py",
            "python3 scripts/check_kotodama_source_registries.py",
            "python3 scripts/check_cli_soracloud_asset_migration.py",
            "python3 scripts/check_iroha_client_test_registry.py",
            "python3 scripts/check_connect_bridge_logical_registry.py",
            "python3 scripts/check_core_sorafs_logical_registry.py",
            "python3 scripts/check_bfv_test_registry.py",
            "python3 scripts/check_core_query_logical_registry.py",
            "python3 scripts/check_iroha_config_user_logical_registry.py",
            "python3 scripts/check_cli_sorafs_logical_registry.py",
            "python3 scripts/check_block_logical_registry.py",
            "python3 scripts/check_torii_soracloud_logical_registry.py",
            "python3 scripts/check_torii_sorafs_api_logical_registry.py",
            "python3 scripts/check_sorafs_orchestrator_cli_logical_registry.py",
            "python3 scripts/check_irohad_main_logical_registry.py",
            "python3 scripts/check_core_domain_logical_registry.py",
            "python3 scripts/check_sorafs_reputation_runtime_logical_registry.py",
            "python3 scripts/check_kura_logical_registry.py",
            "python3 scripts/check_sumeragi_localnet_logical_registry.py",
            "python3 scripts/check_core_soracloud_logical_registry.py",
            "python3 scripts/check_torii_routing_logical_registry.py",
            "python3 scripts/check_sumeragi_v2_logical_registries.py",
            "python3 scripts/check_xtask_sorafs_consolidation.py",
            "python3 scripts/check_current_aware_helper_tranche.py",
            "python3 scripts/check_note_stark_constraint_consolidation.py",
            "python3 scripts/check_zk_current_aware_consolidation.py",
            "python3 scripts/check_exact_assertion_rows.py",
            "python3 scripts/check_sumeragi_v2_core_test_consolidation.py",
            "python3 scripts/check_runtime_provider_broker_alias_consolidation.py",
            "python3 scripts/check_izanami_chaos_consolidation.py",
            "python3 scripts/check_data_model_soracloud_proof_catalog.py",
            "python3 scripts/check_sorafs_chunk_store_cli_consolidation.py",
            "python3 scripts/check_generated_artifacts.py",
            'FULL_REQUESTED: ${{ contains(github.event.pull_request.labels.*.name, '
            "'ci/full') }}",
            'scope_args=(--base "$BASE_SHA")',
            "scope_args=(--all)",
            'python3 scripts/rust_ci.py classify \\ "${scope_args[@]}" \\ '
            "--json-out target/ci/rust-classification.json \\ "
            '--github-output "$GITHUB_OUTPUT"',
        )
        for requirement in classifier_requirements:
            if requirement not in normalized_classifier:
                errors.append(
                    f"PR Rust classifier is missing required behavior: {requirement}"
                )
        for test_path in AUTHENTICATED_INPUT_STATIC_TESTS:
            if normalized_classifier.count(test_path) != 1:
                errors.append(
                    "PR Rust classifier must execute each authenticated-input "
                    f"static test exactly once: {test_path}"
                )
        for test_path in EXECUTION_DISABLED_STATIC_TESTS:
            if normalized_classifier.count(test_path) != 1:
                errors.append(
                    "PR Rust classifier must execute each execution-disabled "
                    f"static test exactly once: {test_path}"
                )

    affected_job = _job_block(workflow, "rust_affected")
    if not affected_job:
        errors.append("PR workflow is missing affected Rust validation")
    else:
        normalized_affected = _normalized(affected_job)
        affected_requirements = (
            "matrix: ${{ fromJSON(needs.rust_changes.outputs.matrix) }}",
            "uses: actions-rust-lang/setup-rust-toolchain@"
            f"{SETUP_RUST_TOOLCHAIN_COMMIT}",
            'cache: "false"',
            f"toolchain: {PINNED_RUST}",
            "uses: actions/setup-python@a26af69be951a213d495a4c3e4e4022e16d87065",
            'python-version: "3.11"',
            "MATRIX_LANE: ${{ matrix.lane }}",
            "MATRIX_PACKAGES: ${{ matrix.packages }}",
            f'{CORRIDOR} "rust-$MATRIX_LANE" -- rust-ci '
            '--packages "$MATRIX_PACKAGES" '
            "--checks clippy,build,test,doc",
        )
        for requirement in affected_requirements:
            if requirement not in normalized_affected:
                errors.append(
                    f"PR affected Rust job is missing required behavior: {requirement}"
                )

    compile_unit_job = _job_block(workflow, "compile_unit_budget")
    if not compile_unit_job:
        errors.append("PR workflow is missing the four-lane compile-unit gate")
    else:
        normalized_compile_unit = _normalized(compile_unit_job)
        compile_unit_requirements = (
            "if: needs.rust_changes.outputs.has_rust == 'true'",
            "needs: rust_changes",
            "runs-on: [self-hosted, Linux, iroha2]",
            'CARGO_INCREMENTAL: "0"',
            "persist-credentials: false",
            "ref: ${{ github.sha }}",
            "uses: actions-rust-lang/setup-rust-toolchain@"
            f"{SETUP_RUST_TOOLCHAIN_COMMIT}",
            'cache: "false"',
            f"toolchain: {PINNED_RUST}",
            *COMPILE_UNIT_PROFILE_COMMANDS,
            COMPILE_UNIT_EVALUATOR,
            "if: always()",
            "name: pr-compile-unit-evidence-${{ github.run_id }}-"
            "${{ github.run_attempt }}",
            "if-no-files-found: error",
        )
        for requirement in compile_unit_requirements:
            if requirement not in normalized_compile_unit:
                errors.append(
                    "PR compile-unit gate is missing required behavior: "
                    f"{requirement}"
                )
        if "continue-on-error" in compile_unit_job:
            errors.append("PR compile-unit gate must propagate a pending baseline")

    required_job = _job_block(workflow, "rust_required")
    if not required_job:
        errors.append("PR workflow is missing the single Rust result aggregator")
    else:
        normalized_required = _normalized(required_job)
        for requirement in (
            "if: always()",
            "needs: [rust_changes, rust_affected, compile_unit_budget]",
            'test "$CLASSIFIER_RESULT" = success',
            'test "$AFFECTED_RESULT" = success',
            'test "$AFFECTED_RESULT" = skipped',
            'test "$COMPILE_UNIT_RESULT" = success',
            'test "$COMPILE_UNIT_RESULT" = skipped',
        ):
            if requirement not in normalized_required:
                errors.append(
                    f"PR Rust result aggregator is missing required behavior: {requirement}"
                )

    numeric_job = _job_block(workflow, "numeric_v1_architecture_parity")
    if not numeric_job:
        errors.append("PR workflow is missing Numeric V1 architecture parity")
        return errors
    if (
        "uses: actions-rust-lang/setup-rust-toolchain@"
        f"{SETUP_RUST_TOOLCHAIN_COMMIT}"
    ) not in numeric_job:
        errors.append(
            "PR numeric parity must install the managed Rust toolchain from the reviewed commit"
        )
    if f"toolchain: {PINNED_RUST}" not in numeric_job:
        errors.append(f"PR numeric parity must pin Rust {PINNED_RUST}")

    numeric_commands = [line.strip() for line in numeric_job.splitlines()]
    for required_command in REQUIRED_NUMERIC_TEST_COMMANDS:
        if required_command not in numeric_commands:
            errors.append(
                "PR numeric parity is missing required command: "
                f"{required_command}"
            )
    for index, command in enumerate(numeric_commands):
        if command.startswith("cargo test ") and not command.startswith(
            "cargo test --locked "
        ):
            errors.append(f"PR numeric parity command is not locked: {command}")
        if command.startswith("cargo "):
            previous = numeric_commands[index - 1] if index else ""
            if not previous.startswith(f"{CORRIDOR} "):
                errors.append(
                    f"PR numeric parity command bypasses authenticated corridor: {command}"
                )
    return errors


def _cargo_bearing_lines(workflow: str) -> list[tuple[str, str]]:
    """Return workflow Cargo command lines with their previous non-empty line."""

    rows = workflow.splitlines()
    commands: list[tuple[str, str]] = []
    for index, row in enumerate(rows):
        stripped = row.strip()
        if not re.match(
            r"^(?:run:\s*)?(?:mold --run )?cargo(?:\s|$)", stripped
        ):
            continue
        if stripped.startswith("run:"):
            commands.append(("", stripped))
            continue
        previous = ""
        for candidate in reversed(rows[:index]):
            if candidate.strip():
                previous = candidate.strip()
                break
        commands.append((previous, stripped))
    return commands


def _validate_authenticated_corridor(release: str, pull_request: str) -> list[str]:
    """Require every workflow Cargo command to be owned by the corridor."""

    errors: list[str] = []
    for workflow_name, workflow in (
        ("workspace_release.yml", release),
        ("pr.yml", pull_request),
    ):
        global_prefix = workflow.split("\njobs:\n", 1)[0]
        if "IROHA_CI_ARTIFACT_TOKEN" in global_prefix:
            errors.append(
                f"{workflow_name} exposes the artifact token outside Cargo steps"
            )
        artifact_markers = (
            "IROHA_CI_ARTIFACT_TOKEN: ${{ github.token }}",
            "scripts/prepare_authenticated_cargo_inputs.py",
        )
        for marker in artifact_markers:
            if marker not in workflow and marker not in RUN_CI_CARGO.read_text(
                encoding="utf-8"
            ):
                errors.append(
                    f"{workflow_name} does not use authenticated Cargo input transport: "
                    f"{marker}"
                )
        for step in re.split(r"(?m)^      - ", workflow)[1:]:
            if CORRIDOR in step and artifact_markers[0] not in step:
                errors.append(
                    f"{workflow_name} Cargo step lacks its scoped artifact token"
                )
        for previous, command in _cargo_bearing_lines(workflow):
            if not previous.startswith(f"{CORRIDOR} "):
                errors.append(
                    f"{workflow_name} bypasses authenticated corridor: {command}"
                )
        forbidden = (
            "cargo +nightly",
            "cargo install",
            "python3 scripts/rust_ci.py run",
            "scripts/fuzz_smoke.sh --strict",
            "bash ci/check_sumeragi_formal.sh",
            "bash ci/check_nexus_cross_dataspace_localnet.sh",
            "bash ci/check_nexus_cross_lane_proofs.sh",
        )
        for marker in forbidden:
            if marker in workflow:
                errors.append(
                    f"{workflow_name} retains an unauthenticated Cargo entrypoint: {marker}"
                )
    workflows = {"workspace_release.yml": release, "pr.yml": pull_request}
    for (workflow_name, job_name), (
        step_name,
        commands,
    ) in SPECIALIZED_FAIL_CLOSED_STEPS.items():
        job = _job_block(workflows[workflow_name], job_name)
        step = _named_step_block(job, step_name)
        expected = _expected_fail_closed_step(step_name, commands)
        advisory_job_control = re.search(
            r"(?m)^    (?:defaults|if):",
            job,
        )
        workflow_defaults = re.search(
            r"(?m)^defaults:",
            workflows[workflow_name].split("\njobs:\n", 1)[0],
        )
        if (
            step.rstrip() != expected.rstrip()
            or "continue-on-error" in job
            or advisory_job_control is not None
            or workflow_defaults is not None
        ):
            errors.append(
                f"{workflow_name} {job_name} fail-closed step must match the "
                "exact static contract"
            )

    evidence_jobs = {
        "workspace_release.yml": {
            "format": "workspace-release-format-cargo-evidence",
            "compile_unit_budget": "workspace-release-compile-unit-evidence",
            "release_protocol": "workspace-release-protocol-cargo-evidence",
            "build": "workspace-release-build-cargo-evidence",
            "doc": "workspace-release-doc-cargo-evidence",
            "test": "workspace-release-test-cargo-evidence",
            "coverage": "workspace-release-coverage-cargo-evidence",
            "clippy": "workspace-release-clippy-cargo-evidence",
        },
        "pr.yml": {
            "pre_build": "pr-pre-build-cargo-evidence",
            "fmt": "pr-format-cargo-evidence",
            "norito_rpc_verify": "pr-norito-rpc-cargo-evidence",
            "numeric_v1_architecture_parity": "pr-numeric-cargo-evidence",
            "compile_unit_budget": "pr-compile-unit-evidence",
            "rust_affected": "pr-rust-${{ matrix.lane }}-cargo-evidence",
        },
    }
    for workflow_name, jobs in evidence_jobs.items():
        workflow = workflows[workflow_name]
        for job_name, artifact_prefix in jobs.items():
            job = _job_block(workflow, job_name)
            markers = (
                "if: always()",
                f"name: {artifact_prefix}",
                "${{ github.run_id }}-${{ github.run_attempt }}",
                "${{ runner.temp }}/iroha-authenticated-cargo-evidence",
                "if-no-files-found: error",
            )
            for marker in markers:
                if marker not in job:
                    errors.append(
                        f"{workflow_name} {job_name} does not retain authenticated "
                        f"Cargo evidence: {marker}"
                    )
    prebuild = _job_block(pull_request, "pre_build")
    for marker in (
        "python3 scripts/check_prebuilt_binary_artifact.py create",
        '--source-commit "$GITHUB_SHA"',
        "--qualification ci/authenticated_cargo_lock.json",
        "name: bins-${{ github.run_id }}-${{ github.run_attempt }}",
    ):
        if marker not in prebuild:
            errors.append(f"PR pre-build does not bind its binary artifact: {marker}")
    if pull_request.count(
        "python3 scripts/check_prebuilt_binary_artifact.py verify"
    ) != 4:
        errors.append(
            "every one of the four PR binary consumers must verify the byte manifest"
        )
    return errors


def test_workspace_release_workflow_is_exact_sha_and_complete() -> None:
    """Every full-workspace release phase is pinned, locked, and exact-source."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    assert _validate_release_workflow(workflow) == []


@pytest.mark.parametrize("test_path", AUTHENTICATED_INPUT_STATIC_TESTS)
def test_release_preflight_rejects_each_input_qualifier_test_removal(
    test_path: str,
) -> None:
    """Every new authenticated-input static test is mandatory at release."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    assert _job_block(workflow, "format").count(test_path) == 1
    mutated = _replace_once_in_job(
        workflow,
        "format",
        test_path,
        "scripts/tests/check_kotodama_docs_test.py",
    )
    errors = _validate_release_workflow(mutated)
    assert WORKSPACE_RELEASE_PREFLIGHT_ERROR in errors
    assert (
        "format must execute each authenticated-input static test exactly once: "
        + test_path
    ) in errors


@pytest.mark.parametrize("test_path", AUTHENTICATED_INPUT_STATIC_TESTS)
def test_pr_classifier_rejects_each_input_qualifier_test_removal(
    test_path: str,
) -> None:
    """Every new authenticated-input static test is mandatory on Rust PRs."""

    workflow = PR_WORKFLOW.read_text(encoding="utf-8")
    assert _job_block(workflow, "rust_changes").count(test_path) == 1
    mutated = _replace_once_in_job(
        workflow,
        "rust_changes",
        test_path,
        "scripts/tests/check_kotodama_docs_test.py",
    )
    errors = _validate_pr_parity(mutated)
    assert any(
        "PR Rust classifier is missing required behavior" in error
        for error in errors
    )
    assert (
        "PR Rust classifier must execute each authenticated-input static test "
        f"exactly once: {test_path}"
    ) in errors


def test_release_protocol_filters_resolve_current_grouped_targets() -> None:
    """Every protocol filter selects concrete tests in its grouped harness."""

    ivm_group_01 = (ROOT / "crates/ivm/tests/grouped/group_01.rs").read_text(
        encoding="utf-8"
    )
    ivm_group_06 = (ROOT / "crates/ivm/tests/grouped/group_06.rs").read_text(
        encoding="utf-8"
    )
    data_model_group_02 = (
        ROOT / "crates/iroha_data_model/tests/grouped/group_02.rs"
    ).read_text(encoding="utf-8")
    assert 'mod abi_syscall_list_golden;' in ivm_group_01
    assert 'mod abi_hash_versions;' in ivm_group_01
    assert 'mod pointer_type_ids_golden;' in ivm_group_06
    assert 'mod signed_block_roundtrip;' in data_model_group_02
    assert 'mod norito_chain_layout;' in data_model_group_02
    assert 'mod sumeragi_v2_cross_sdk_fixtures;' in data_model_group_02

    abi_hash_source = (ROOT / "crates/ivm/tests/abi_hash_versions.rs").read_text(
        encoding="utf-8"
    )
    for test_name in (
        "abi_hash_is_stable",
        "abi_hash_matches_v1_golden",
        "abi_hash_has_valid_iroha_hash_marker",
    ):
        assert f"fn {test_name}(" in abi_hash_source
        assert f"abi_hash_versions::{test_name}".startswith("abi_hash_versions::")

    signed_block_tests = {
        "signed_block_roundtrip": (
            ROOT / "crates/iroha_data_model/tests/signed_block_roundtrip.rs",
            ("canonical_signed_block_wire_roundtrip_uses_default_layout_flags",),
        ),
        "norito_chain_layout": (
            ROOT / "crates/iroha_data_model/tests/norito_chain_layout.rs",
            (
                "signed_block_wire_accepts_default_and_rejects_non_default_layout_flags",
                "canonical_signed_block_wire_uses_compact_default",
                "signed_block_wire_rejects_header_tampering",
            ),
        ),
    }
    for module, (path, test_names) in signed_block_tests.items():
        source = path.read_text(encoding="utf-8")
        for test_name in test_names:
            assert f"fn {test_name}(" in source
            assert "signed_block_wire" in f"{module}::{test_name}"

    cross_sdk_source = (
        ROOT / "crates/iroha_data_model/tests/sumeragi_v2_cross_sdk_fixtures.rs"
    ).read_text(encoding="utf-8")
    for test_name in (
        "shared_sdk_accept_fixtures_are_exact_current_rust_encodings",
        "shared_sdk_negative_fixtures_fail_rust_structure_or_protocol_validation",
    ):
        assert f"fn {test_name}(" in cross_sdk_source

    cargo_toml = (ROOT / "crates/iroha_data_model/Cargo.toml").read_text(
        encoding="utf-8"
    )
    assert 'name = "sumeragi_v2_wire_fixtures"' in cargo_toml
    assert 'required-features = ["dev-tools"]' in cargo_toml

    kura_source = (ROOT / "crates/iroha_core/src/kura.rs").read_text(
        encoding="utf-8"
    )
    lane_geometry_source = (
        ROOT / "crates/iroha_core/src/kura/lane_geometry.rs"
    ).read_text(encoding="utf-8")
    sumeragi_modules = (ROOT / "crates/iroha_core/src/sumeragi/mod.rs").read_text(
        encoding="utf-8"
    )
    recovery_source = (
        ROOT / "crates/iroha_core/src/sumeragi/v2_recovery.rs"
    ).read_text(encoding="utf-8")
    lifecycle_recovery_source = (
        ROOT / "crates/iroha_core/src/sumeragi/v2_lifecycle_recovery.rs"
    ).read_text(encoding="utf-8")
    assert "pub(crate) mod tests {" in kura_source
    assert "mod lane_geometry;" in kura_source
    assert "mod tests {" in lane_geometry_source
    assert "pub(crate) mod v2_recovery;" in sumeragi_modules
    assert "pub(crate) mod v2_lifecycle_recovery;" in sumeragi_modules
    assert "mod tests {" in recovery_source
    assert "mod tests;" in lifecycle_recovery_source


def test_pr_workflow_retains_locked_workspace_and_numeric_parity() -> None:
    """PR routing fails closed while retaining pinned numeric tests."""

    workflow = PR_WORKFLOW.read_text(encoding="utf-8")
    assert _validate_pr_parity(workflow) == []


def test_all_workflow_cargo_is_owned_by_authenticated_corridor() -> None:
    """No direct, nested, install, fuzz, or specialized Cargo path may bypass."""

    assert _validate_authenticated_corridor(
        RELEASE_WORKFLOW.read_text(encoding="utf-8"),
        PR_WORKFLOW.read_text(encoding="utf-8"),
    ) == []


def test_external_lock_qualification_has_an_exact_lifecycle_state() -> None:
    """The checked lock identity is either honestly pending or fully reviewed."""

    payload = json.loads(QUALIFICATION.read_text(encoding="utf-8"))
    if payload.get("qualification") == "pending":
        assert payload == _pending_qualification()
    else:
        _assert_rigorously_qualified(payload)


def test_compile_unit_baseline_pins_the_cross_platform_measurement_scope() -> None:
    """The checked-in ratchet describes exactly the graph enforced in CI."""

    payload = json.loads(COMPILE_UNIT_BASELINE.read_text(encoding="utf-8"))
    validated = COMPILE_UNIT_GUARD.load_baseline(COMPILE_UNIT_BASELINE)
    assert payload["schema_version"] == 3
    assert payload["artifact_identity"] == COMPILE_UNIT_ARTIFACT_IDENTITY
    assert payload["required_rust_release"] == PINNED_RUST
    assert payload["policy"] == {
        "max_compile_unit_growth": 0,
        "required_profile_mode": "cold",
    }
    assert set(payload["lanes"]) == {
        "iroha_data_model_lib",
        "irohad_iroha3d",
        "iroha_cli_iroha",
        "workspace_release",
    }
    status = payload["baseline_identity"]["status"]
    assert status in {"pending", "qualified"}
    assert all(lane["status"] == status for lane in payload["lanes"].values())
    assert validated["baseline_identity"]["status"] == status
    if status == "pending":
        assert payload["baseline_identity"]["reason"]
        assert all(
            payload["baseline_identity"][field] is None
            for field in (
                "cargo_lock_bytes",
                "cargo_lock_sha256",
                "comparison_identity",
                "git_revision",
                "manifest_tree_sha256",
                "source_sha256",
            )
        )
        for lane in payload["lanes"].values():
            assert lane["reason"]
            assert all(
                lane[field] is None
                for field in (
                    "cargo_message_log_bytes",
                    "cargo_message_log_sha256",
                    "compile_units",
                    "profile_report_sha256",
                    "unit_inventory_sha256",
                )
            )


ReleaseMutation = Callable[[str], str]


@pytest.mark.parametrize(
    ("mutation", "expected_error"),
    (
        (
            lambda workflow: _replace_once(
                workflow,
                '  schedule:\n    - cron: "17 2 * * *"',
                "",
            ),
            "release workflow must run nightly",
        ),
        (
            lambda workflow: _replace_once(
                workflow, '    tags: ["v*"]', '    tags: ["release-*"]'
            ),
            "release workflow must run on main and v* pushes",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "group: workspace-release-${{ github.sha }}",
                "group: workspace-release-${{ github.ref }}",
            ),
            "release concurrency must be scoped to the exact SHA",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "cancel-in-progress: false",
                "cancel-in-progress: true",
            ),
            "release evidence must not be cancelled by ref movement",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "WORKFLOW_SHA: ${{ github.workflow_sha }}",
                "WORKFLOW_SHA: ${{ github.sha }}",
            ),
            "format must verify the exact workflow SHA: WORKFLOW_SHA: ${{ github.workflow_sha }}",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "toolchain: 1.93.1",
                "toolchain: stable",
            ),
            "format must pin Rust 1.93.1",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                f"actions-rust-lang/setup-rust-toolchain@{SETUP_RUST_TOOLCHAIN_COMMIT}",
                "actions-rust-lang/setup-rust-toolchain@v1",
            ),
            "format must install the managed Rust toolchain from the reviewed commit",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "          pytests/scripts/workspace_release_gate_test.py\n",
                "          pytests/scripts/check_kotodama_docs_test.py\n",
            ),
            WORKSPACE_RELEASE_PREFLIGHT_ERROR,
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "format",
                PAIRED_PROFILE_STATIC_TESTS[0],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            WORKSPACE_RELEASE_PREFLIGHT_ERROR,
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "format",
                PAIRED_PROFILE_STATIC_TESTS[1],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            WORKSPACE_RELEASE_PREFLIGHT_ERROR,
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "format",
                EXECUTION_DISABLED_STATIC_TESTS[0],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            WORKSPACE_RELEASE_PREFLIGHT_ERROR,
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "format",
                EXECUTION_DISABLED_STATIC_TESTS[1],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            WORKSPACE_RELEASE_PREFLIGHT_ERROR,
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "format",
                EXECUTION_DISABLED_STATIC_TESTS[2],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            WORKSPACE_RELEASE_PREFLIGHT_ERROR,
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "format",
                EXECUTION_DISABLED_STATIC_TESTS[3],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            WORKSPACE_RELEASE_PREFLIGHT_ERROR,
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "format",
                "--require-objective",
                "--report-objective",
            ),
            f"format is missing required command: {SOURCE_OBJECTIVE_COMMAND}",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "format",
                "name: workspace-release-source-objective",
                "name: source-lines",
            ),
            "format is missing required command: name: workspace-release-source-objective",
        ),
        (
            lambda workflow: _remove_job_need(workflow, "adversarial", "format"),
            "adversarial must depend on the source-objective format preflight",
        ),
        (
            _move_source_objective_after_cargo,
            "format must enforce the source objective before its first Cargo command",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "compile_unit_budget",
                'CARGO_INCREMENTAL: "0"',
                'CARGO_INCREMENTAL: "1"',
            ),
            "compile_unit_budget is missing required command: "
            'CARGO_INCREMENTAL: "0"',
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "compile_unit_budget",
                "python3 scripts/check_compile_unit_budget.py",
                "true # compile-unit evaluator removed",
            ),
            "compile_unit_budget is missing required command: "
            + COMPILE_UNIT_EVALUATOR,
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "compile_unit_budget",
                "      - name: Enforce the reviewed compile-unit baseline\n"
                "        shell: bash\n",
                "      - name: Enforce the reviewed compile-unit baseline\n"
                "        continue-on-error: true\n"
                "        shell: bash\n",
            ),
            "release compile-unit gate must propagate a pending baseline",
        ),
        (
            lambda workflow: _remove_job_need(
                workflow, "build", "compile_unit_budget"
            ),
            "build must depend on the compile-unit gate",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "cargo doc --locked --workspace --no-deps --all-features",
                "cargo doc --locked --workspace --no-deps",
            ),
            "doc is missing required command: scripts/run_ci_cargo.sh release-doc -- "
            "cargo doc --locked --workspace --no-deps --all-features",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "cargo test --locked --workspace --no-fail-fast",
                "cargo test --workspace --no-fail-fast",
            ),
            "test is missing required command: scripts/run_ci_cargo.sh release-test -- "
            "cargo test --locked --workspace --no-fail-fast",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "coverallsapp/github-action@648a8eb78e6d50909eff900e4ec85cab4524a45b",
                "coverallsapp/github-action@main",
            ),
            "coverage is missing required command: uses: coverallsapp/github-action@648a8eb78e6d50909eff900e4ec85cab4524a45b",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "cargo clippy --locked --workspace --all-targets --all-features",
                "cargo clippy --locked --workspace --all-targets",
            ),
            "clippy is missing required command: scripts/run_ci_cargo.sh release-clippy -- "
            "cargo clippy --locked --workspace --all-targets --all-features -- -D warnings",
        ),
    ),
)
def test_release_workflow_guard_rejects_weakening(
    mutation: ReleaseMutation, expected_error: str
) -> None:
    """Representative trigger, source, toolchain, and command drift fails closed."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    assert expected_error in _validate_release_workflow(mutation(workflow))


@pytest.mark.parametrize(
    ("old", "new", "command_index"),
    (
        ("abi_syscall_list_golden::", "abi_syscall_list_golden_removed::", 0),
        ("pointer_type_ids_golden::", "pointer_type_ids_golden_removed::", 1),
        ("abi_hash_versions::", "abi_hash_versions_removed::", 2),
        ("signed_block_wire", "signed_block_roundtrip", 3),
        (
            "sumeragi_v2_cross_sdk_fixtures::",
            "sumeragi_v2_cross_sdk_fixtures_removed::",
            4,
        ),
        (
            "--bin sumeragi_v2_wire_fixtures -- --check",
            "--bin sumeragi_v2_wire_fixtures",
            5,
        ),
        (
            "kura::tests -- --test-threads=1",
            "kura::tests::progress_witness_durability:: -- --test-threads=1",
            6,
        ),
        (
            "kura::lane_geometry::tests -- --test-threads=1",
            "kura::lane_geometry::tests::first_release_retirement -- --test-threads=1",
            7,
        ),
        (
            "sumeragi::v2_recovery::tests:: -- --test-threads=1",
            "sumeragi::v2_recovery::tests::startup_plan -- --test-threads=1",
            8,
        ),
        (
            "sumeragi::v2_lifecycle_recovery::tests -- --test-threads=1",
            "sumeragi::v2_lifecycle_recovery::tests::generation_takeover "
            "-- --test-threads=1",
            9,
        ),
    ),
)
def test_release_protocol_guard_rejects_each_command_weakening(
    old: str, new: str, command_index: int
) -> None:
    """Every named release-protocol command is independently mandatory."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _replace_once_in_job(workflow, "release_protocol", old, new)
    assert (
        "release_protocol is missing required command: "
        + RELEASE_PROTOCOL_COMMANDS[command_index]
        in _validate_release_workflow(mutated)
    )


@pytest.mark.parametrize("job_name", RELEASE_PROTOCOL_DEPENDENTS)
def test_release_protocol_guard_rejects_each_downstream_dependency_removal(
    job_name: str,
) -> None:
    """Every full-validation claimant waits for protocol evidence."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _remove_job_need(workflow, job_name, "release_protocol")
    assert (
        f"{job_name} must depend on the release-protocol gate"
        in _validate_release_workflow(mutated)
    )


@pytest.mark.parametrize("dependency", ("format", "compile_unit_budget"))
def test_release_protocol_guard_rejects_preflight_dependency_removal(
    dependency: str,
) -> None:
    """Protocol tests cannot bypass either exact-source preflight."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _remove_job_need(workflow, "release_protocol", dependency)
    assert (
        "release_protocol must depend on format and the compile-unit gate"
        in _validate_release_workflow(mutated)
    )


@pytest.mark.parametrize(
    ("old", "new", "expected_error"),
    (
        (
            "if: always()",
            "if: success()",
            "release_protocol is missing required command: if: always()",
        ),
        (
            "name: workspace-release-protocol-cargo-evidence-${{ github.run_id }}-"
            "${{ github.run_attempt }}",
            "name: workspace-release-protocol-cargo-evidence",
            "release_protocol is missing required command: name: "
            "workspace-release-protocol-cargo-evidence-${{ github.run_id }}-"
            "${{ github.run_attempt }}",
        ),
        (
            "path: ${{ runner.temp }}/iroha-authenticated-cargo-evidence",
            "path: target",
            "release_protocol is missing required command: path: "
            "${{ runner.temp }}/iroha-authenticated-cargo-evidence",
        ),
        (
            "if-no-files-found: error",
            "if-no-files-found: warn",
            "release_protocol is missing required command: if-no-files-found: error",
        ),
    ),
)
def test_release_protocol_guard_rejects_evidence_weakening(
    old: str, new: str, expected_error: str
) -> None:
    """Protocol evidence remains attempt-qualified and fail-closed."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _replace_once_in_job(workflow, "release_protocol", old, new)
    assert expected_error in _validate_release_workflow(mutated)


@pytest.mark.parametrize(
    ("old", "new", "expected_error"),
    (
        (
            f"uses: actions/checkout@{CHECKOUT_COMMIT}",
            "uses: actions/checkout@v4",
            "release_protocol must verify the exact workflow SHA: "
            f"uses: actions/checkout@{CHECKOUT_COMMIT}",
        ),
        (
            "fetch-depth: 1",
            "fetch-depth: 0",
            "release_protocol must verify the exact workflow SHA: fetch-depth: 1",
        ),
        (
            "WORKFLOW_SHA: ${{ github.workflow_sha }}",
            "WORKFLOW_SHA: ${{ github.sha }}",
            "release_protocol must verify the exact workflow SHA: "
            "WORKFLOW_SHA: ${{ github.workflow_sha }}",
        ),
        (
            f"actions-rust-lang/setup-rust-toolchain@{SETUP_RUST_TOOLCHAIN_COMMIT}",
            "actions-rust-lang/setup-rust-toolchain@v1",
            "release_protocol must install the managed Rust toolchain from the "
            "reviewed commit",
        ),
        (
            f"toolchain: {PINNED_RUST}",
            "toolchain: stable",
            f"release_protocol must pin Rust {PINNED_RUST}",
        ),
    ),
)
def test_release_protocol_guard_rejects_source_or_toolchain_weakening(
    old: str, new: str, expected_error: str
) -> None:
    """The protocol job uses the release workflow's exact source pattern."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _replace_once_in_job(workflow, "release_protocol", old, new)
    assert expected_error in _validate_release_workflow(mutated)


def test_release_protocol_guard_rejects_job_removal_or_continue_on_error() -> None:
    """The gate itself cannot disappear or become advisory."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    removed = _remove_job(workflow, "release_protocol")
    assert (
        "release workflow is missing the release_protocol job"
        in _validate_release_workflow(removed)
    )
    advisory = _replace_once_in_job(
        workflow,
        "release_protocol",
        "    timeout-minutes: 360\n",
        "    timeout-minutes: 360\n    continue-on-error: true\n",
    )
    assert (
        "release protocol gate must propagate Cargo failures"
        in _validate_release_workflow(advisory)
    )


@pytest.mark.parametrize("job_name", FOUR_VALIDATOR_DEPENDENTS)
def test_four_validator_guard_rejects_each_downstream_dependency_removal(
    job_name: str,
) -> None:
    """Every full-validation claimant waits for the explicit network blocker."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _remove_job_need(workflow, job_name, "four_validator_protocol")
    assert (
        f"{job_name} must depend on the four-validator protocol gate"
        in _validate_release_workflow(mutated)
    )


@pytest.mark.parametrize(
    "dependency", ("format", "compile_unit_budget", "release_protocol")
)
def test_four_validator_guard_rejects_preflight_dependency_removal(
    dependency: str,
) -> None:
    """The network contract remains ordered after every earlier release gate."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _remove_job_need(workflow, "four_validator_protocol", dependency)
    assert (
        "four_validator_protocol must follow format, compile-unit, and "
        "release-protocol gates"
        in _validate_release_workflow(mutated)
    )


@pytest.mark.parametrize(
    ("old", "new", "expected_error"),
    (
        (
            "needs.format.result == 'success'",
            "needs.format.result == 'failure'",
            "four_validator_protocol must run only after every prerequisite succeeds",
        ),
        (
            "needs.compile_unit_budget.result == 'success'",
            "needs.compile_unit_budget.result == 'failure'",
            "four_validator_protocol must run only after every prerequisite succeeds",
        ),
        (
            "needs.release_protocol.result == 'success'",
            "needs.release_protocol.result == 'failure'",
            "four_validator_protocol must run only after every prerequisite succeeds",
        ),
        (
            "python3 scripts/check_authenticated_four_validator_contract.py",
            "true # four-validator contract removed",
            "four_validator_protocol is missing required behavior: "
            + FOUR_VALIDATOR_CONTRACT_COMMAND,
        ),
        (
            "scripts/run_ci_cargo.sh four_validator_release_v1 --suite four-validator-release-v1",
            "cargo test --locked -p integration_tests",
            "four_validator_protocol must not run a direct Cargo command",
        ),
        (
            '--json-out "$RUNNER_TEMP/iroha-four-validator-contract.json"',
            '--json-out "$RUNNER_TEMP/advisory.json"',
            "four_validator_protocol is missing required behavior: "
            + FOUR_VALIDATOR_CONTRACT_COMMAND,
        ),
        (
            "        if: always()\n",
            "        if: success()\n",
            "four_validator_protocol is missing required behavior: if: always()",
        ),
        (
            "name: workspace-release-four-validator-evidence-"
            "${{ github.run_id }}-${{ github.run_attempt }}",
            "name: workspace-release-four-validator-evidence",
            "four_validator_protocol is missing required behavior: name: "
            "workspace-release-four-validator-evidence-"
            "${{ github.run_id }}-${{ github.run_attempt }}",
        ),
        (
            "${{ runner.temp }}/iroha-authenticated-cargo-evidence",
            "target/four-validator-evidence",
            "four_validator_protocol is missing required behavior: "
            + FOUR_VALIDATOR_EVIDENCE,
        ),
        (
            "${{ runner.temp }}/iroha-authenticated-cargo-evidence/"
            "four_validator_release_v1-transcripts",
            "target/four-validator-transcripts",
            "four_validator_protocol is missing required behavior: "
            + FOUR_VALIDATOR_TRANSCRIPTS,
        ),
        (
            "if-no-files-found: error",
            "if-no-files-found: warn",
            "four_validator_protocol is missing required behavior: "
            "if-no-files-found: error",
        ),
    ),
)
def test_four_validator_guard_rejects_contract_or_evidence_weakening(
    old: str, new: str, expected_error: str
) -> None:
    """The preflight, fixed suite, and durable evidence cannot be weakened."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _replace_once_in_job(workflow, "four_validator_protocol", old, new)
    assert expected_error in _validate_release_workflow(mutated)


def test_four_validator_guard_rejects_job_removal_or_advisory_status() -> None:
    """The four-validator suite cannot disappear or become advisory."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    removed = _remove_job(workflow, "four_validator_protocol")
    assert (
        "release workflow is missing the four_validator_protocol job"
        in _validate_release_workflow(removed)
    )
    advisory = _replace_once_in_job(
        workflow,
        "four_validator_protocol",
        "    timeout-minutes: 360\n",
        "    timeout-minutes: 360\n    continue-on-error: true\n",
    )
    assert (
        "four-validator suite must propagate qualification or runtime failures"
        in _validate_release_workflow(advisory)
    )


@pytest.mark.parametrize(
    ("old", "new", "expected_error"),
    (
        (
            f"actions/checkout@{CHECKOUT_COMMIT}",
            "actions/checkout@v4",
            "four_validator_protocol is missing required behavior: "
            f"uses: actions/checkout@{CHECKOUT_COMMIT}",
        ),
        (
            "WORKFLOW_SHA: ${{ github.workflow_sha }}",
            "WORKFLOW_SHA: ${{ github.sha }}",
            "four_validator_protocol is missing required behavior: "
            "WORKFLOW_SHA: ${{ github.workflow_sha }}",
        ),
        (
            "actions/setup-python@a26af69be951a213d495a4c3e4e4022e16d87065",
            "actions/setup-python@v6",
            "four_validator_protocol is missing required behavior: "
            "uses: actions/setup-python@"
            "a26af69be951a213d495a4c3e4e4022e16d87065",
        ),
    ),
)
def test_four_validator_guard_rejects_source_tool_weakening(
    old: str, new: str, expected_error: str
) -> None:
    """The execution-free gate still authenticates its exact source and Python."""

    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _replace_once_in_job(workflow, "four_validator_protocol", old, new)
    assert expected_error in _validate_release_workflow(mutated)


@pytest.mark.parametrize(
    ("old", "new", "expected_error"),
    (
        (
            "runs-on: [self-hosted, Linux, iroha2]",
            "runs-on: ubuntu-latest",
            "four_validator_protocol is missing required behavior: "
            "runs-on: [self-hosted, Linux, iroha2]",
        ),
        (
            "image: hyperledger/iroha2-ci:nightly-2025-05-08",
            "image: latest",
            "four_validator_protocol is missing required behavior: container: "
            "image: hyperledger/iroha2-ci:nightly-2025-05-08",
        ),
        (
            "toolchain: 1.93.1",
            "toolchain: stable",
            "four_validator_protocol is missing required behavior: toolchain: 1.93.1",
        ),
        (
            "IROHA_CI_ARTIFACT_TOKEN: ${{ github.token }}",
            "IROHA_CI_ARTIFACT_TOKEN: unreviewed",
            "four_validator_protocol is missing required behavior: "
            "IROHA_CI_ARTIFACT_TOKEN: ${{ github.token }}",
        ),
        (
            "four_validator_release_v1 --suite four-validator-release-v1",
            "four_validator_release_v1 --suite four-validator-release-v2",
            "four_validator_protocol is missing required behavior: "
            + FOUR_VALIDATOR_SUITE_COMMAND,
        ),
        (
            "four_validator_release_v1 --suite four-validator-release-v1",
            "weakened_label --suite four-validator-release-v1",
            "four_validator_protocol is missing required behavior: "
            + FOUR_VALIDATOR_SUITE_COMMAND,
        ),
    ),
)
def test_four_validator_guard_rejects_runtime_corridor_weakening(
    old: str, new: str, expected_error: str
) -> None:
    workflow = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _replace_once_in_job(workflow, "four_validator_protocol", old, new)
    assert expected_error in _validate_release_workflow(mutated)


@pytest.mark.parametrize(
    ("mutation", "expected_error"),
    (
        (
            lambda workflow: _replace_once(
                workflow,
                "python3 -m pytest -q pytests/scripts/workspace_release_gate_test.py",
                "python3 -m pytest -q pytests/scripts/check_kotodama_docs_test.py",
            ),
            "PR workflow must execute the workspace release semantics guard",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "    paths-ignore:\n",
                "    paths_ignore:\n",
            ),
            "PR workflow must use the valid paths-ignore trigger key",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "sumeragi_formal",
                '--expected-source-commit "$GITHUB_SHA"',
                '--expected-source-commit "unreviewed"',
            ),
            "PR formal preflight is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/run_authenticated_sumeragi_formal_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                '          scope_args=(--base "$BASE_SHA")\n',
                "          scope_args=(--paths specs/index.md)\n",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_cargo_feature_hygiene.py",
                "true # Cargo feature guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_workspace_target_inventory.py",
                "true # Cargo target guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                PAIRED_PROFILE_STATIC_TESTS[0],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                PAIRED_PROFILE_STATIC_TESTS[1],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                EXECUTION_DISABLED_STATIC_TESTS[0],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                EXECUTION_DISABLED_STATIC_TESTS[1],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                EXECUTION_DISABLED_STATIC_TESTS[2],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                EXECUTION_DISABLED_STATIC_TESTS[3],
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_cli_soracloud_asset_migration_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_ivm_kotodama_integration_assets_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_ivm_kotodama_integration_assets.py",
                "true # IVM Kotodama integration asset guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_kotodama_source_registries_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_kotodama_source_registries.py",
                "true # Kotodama source-registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_cli_soracloud_asset_migration.py",
                "true # CLI SoraCloud asset guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_iroha_client_test_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_iroha_client_test_registry.py",
                "true # Iroha client registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_connect_bridge_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_connect_bridge_logical_registry.py",
                "true # Connect bridge registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_core_sorafs_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_core_sorafs_logical_registry.py",
                "true # Core SoraFS registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "pytests/scripts/check_bfv_test_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_bfv_test_registry.py",
                "true # BFV logical registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_core_query_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_core_query_logical_registry.py",
                "true # Core query registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_iroha_config_user_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_iroha_config_user_logical_registry.py",
                "true # iroha_config user registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_cli_sorafs_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_cli_sorafs_logical_registry.py",
                "true # CLI SoraFS registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_block_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_block_logical_registry.py",
                "true # Core block registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_torii_soracloud_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_torii_soracloud_logical_registry.py",
                "true # Torii SoraCloud registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_torii_sorafs_api_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_torii_sorafs_api_logical_registry.py",
                "true # Torii SoraFS API registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_sorafs_orchestrator_cli_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_sorafs_orchestrator_cli_logical_registry.py",
                "true # SoraFS orchestrator CLI registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_irohad_main_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_irohad_main_logical_registry.py",
                "true # irohad main registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_core_domain_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_core_domain_logical_registry.py",
                "true # Core domain registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_sorafs_reputation_runtime_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_sorafs_reputation_runtime_logical_registry.py",
                "true # SoraFS reputation runtime registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_kura_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_kura_logical_registry.py",
                "true # Kura logical registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_sumeragi_localnet_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_sumeragi_localnet_logical_registry.py",
                "true # Sumeragi localnet registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_core_soracloud_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_core_soracloud_logical_registry.py",
                "true # Core SoraCloud registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_torii_routing_logical_registry_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_torii_routing_logical_registry.py",
                "true # Torii routing registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_sumeragi_v2_logical_registries_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_sumeragi_v2_logical_registries.py",
                "true # Sumeragi v2 logical registry guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_xtask_sorafs_consolidation_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_xtask_sorafs_consolidation.py",
                "true # SoraFS xtask consolidation guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_current_aware_helper_tranche_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_current_aware_helper_tranche.py",
                "true # current-aware helper guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_note_stark_constraint_consolidation_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_note_stark_constraint_consolidation.py",
                "true # note STARK constraint guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_zk_current_aware_consolidation_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_zk_current_aware_consolidation.py",
                "true # core ZK consolidation guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_exact_assertion_rows_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_exact_assertion_rows.py",
                "true # exact assertion-row guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_sumeragi_v2_core_test_consolidation_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_sumeragi_v2_core_test_consolidation.py",
                "true # Sumeragi v2 core test guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_runtime_provider_broker_alias_consolidation_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_runtime_provider_broker_alias_consolidation.py",
                "true # runtime-provider broker alias guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_izanami_chaos_consolidation_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_izanami_chaos_consolidation.py",
                "true # Izanami chaos consolidation guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "scripts/tests/check_data_model_soracloud_proof_catalog_test.py",
                "scripts/tests/check_kotodama_docs_test.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_data_model_soracloud_proof_catalog.py",
                "true # data-model SoraCloud proof catalog guard removed",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_changes",
                "python3 scripts/check_source_file_budget.py --require-objective --json-out target/ci/source-objective.json",
                "python3 scripts/check_source_file_budget.py",
            ),
            "PR Rust classifier is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_affected",
                "--checks clippy,build,test,doc",
                "--checks build",
            ),
            "PR affected Rust job is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_affected",
                f"toolchain: {PINNED_RUST}",
                "toolchain: stable",
            ),
            "PR affected Rust job is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "compile_unit_budget",
                'CARGO_INCREMENTAL: "0"',
                'CARGO_INCREMENTAL: "1"',
            ),
            "PR compile-unit gate is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "compile_unit_budget",
                "cargo build --locked -p iroha_cli --bin iroha",
                "cargo build --locked -p iroha_cli --bins",
            ),
            "PR compile-unit gate is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "compile_unit_budget",
                "python3 scripts/check_compile_unit_budget.py",
                "true # compile-unit evaluator removed",
            ),
            "PR compile-unit gate is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "compile_unit_budget",
                "      - name: Enforce the reviewed compile-unit baseline\n"
                "        shell: bash\n",
                "      - name: Enforce the reviewed compile-unit baseline\n"
                "        continue-on-error: true\n"
                "        shell: bash\n",
            ),
            "PR compile-unit gate must propagate a pending baseline",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_required",
                '          test "$CLASSIFIER_RESULT" = success\n',
                "          true\n",
            ),
            "PR Rust result aggregator is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "rust_required",
                '            test "$COMPILE_UNIT_RESULT" = success\n',
                "            true # compile-unit result ignored\n",
            ),
            "PR Rust result aggregator is missing required behavior",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "numeric_v1_architecture_parity",
                "          toolchain: 1.93.1\n"
                "      - name: Verify canonical numeric fixtures",
                "          toolchain: stable\n"
                "      - name: Verify canonical numeric fixtures",
            ),
            "PR numeric parity must pin Rust 1.93.1",
        ),
        (
            lambda workflow: _replace_once_in_job(
                workflow,
                "numeric_v1_architecture_parity",
                f"actions-rust-lang/setup-rust-toolchain@{SETUP_RUST_TOOLCHAIN_COMMIT}",
                "actions-rust-lang/setup-rust-toolchain@v1",
            ),
            "PR numeric parity must install the managed Rust toolchain from the reviewed commit",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "cargo test --locked -p ivm --test ivm_group_06 numeric_",
                "cargo test -p ivm --test ivm_group_06 numeric_",
            ),
            "PR numeric parity command is not locked",
        ),
        (
            lambda workflow: _replace_once(
                workflow,
                "cargo test --locked -p ivm --test ivm_group_03 gas_schedule_hash",
                "true # numeric gas schedule coverage removed",
            ),
            "PR numeric parity is missing required command",
        ),
    ),
)
def test_pr_workflow_guard_rejects_parity_weakening(
    mutation: ReleaseMutation, expected_error: str
) -> None:
    """PR workspace selection, toolchain pinning, and locking fail closed."""

    workflow = PR_WORKFLOW.read_text(encoding="utf-8")
    assert any(
        expected_error in error for error in _validate_pr_parity(mutation(workflow))
    )


@pytest.mark.parametrize(
    ("workflow_name", "old", "new", "expected"),
    (
        (
            "release",
            "          scripts/run_ci_cargo.sh release-build --\n",
            "          true # corridor removed\n",
            "workspace_release.yml bypasses authenticated corridor",
        ),
        (
            "pr",
            "          scripts/run_ci_cargo.sh numeric-v1 -- \\\n",
            "          true # corridor removed\n",
            "pr.yml bypasses authenticated corridor",
        ),
        (
            "release",
            "          scripts/run_ci_cargo.sh iroha_data_model_lib --profile -- \\\n",
            "          true # profiler corridor removed\n",
            "workspace_release.yml bypasses authenticated corridor",
        ),
        (
            "pr",
            "          python3 scripts/run_authenticated_sumeragi_formal.py \\\n",
            "          bash ci/check_sumeragi_formal.sh\n",
            "pr.yml retains an unauthenticated Cargo entrypoint",
        ),
    ),
)
def test_authenticated_corridor_contract_rejects_bypass_mutations(
    workflow_name: str, old: str, new: str, expected: str
) -> None:
    release = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    pull_request = PR_WORKFLOW.read_text(encoding="utf-8")
    if workflow_name == "release":
        release = _replace_once(release, old, new)
    else:
        pull_request = _replace_once(pull_request, old, new)
    assert any(
        expected in error
        for error in _validate_authenticated_corridor(release, pull_request)
    )


@pytest.mark.parametrize(
    ("workflow_name", "job_name", "old", "new"),
    (
        (
            "release",
            "adversarial",
            '            --json-out "$RUNNER_TEMP/authenticated-fuzz-preflight.json"\n',
            '            --json-out "$RUNNER_TEMP/authenticated-fuzz-preflight.json" || true\n',
        ),
        (
            "pr",
            "sumeragi_formal",
            '            --json-out "$RUNNER_TEMP/sumeragi-formal-preflight.json"\n',
            '            --json-out "$RUNNER_TEMP/sumeragi-formal-preflight.json" || true\n',
        ),
        (
            "pr",
            "nexus_cross_dataspace_localnet",
            '            --json-out "$RUNNER_TEMP/nexus-cross-dataspace-preflight.json"\n',
            '            --json-out "$RUNNER_TEMP/nexus-cross-dataspace-preflight.json" || true\n',
        ),
        (
            "pr",
            "nexus_cross_lane_proofs",
            '            --json-out "$RUNNER_TEMP/nexus-cross-lane-preflight.json"\n',
            '            --json-out "$RUNNER_TEMP/nexus-cross-lane-preflight.json" || true\n',
        ),
    ),
)
def test_specialized_blockers_reject_advisory_or_conditional_exit(
    workflow_name: str, job_name: str, old: str, new: str
) -> None:
    """Every unqualified lane must retain its exact failing preflight."""

    release = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    pull_request = PR_WORKFLOW.read_text(encoding="utf-8")
    if workflow_name == "release":
        release = _replace_once_in_job(release, job_name, old, new)
        filename = "workspace_release.yml"
    else:
        pull_request = _replace_once_in_job(pull_request, job_name, old, new)
        filename = "pr.yml"
    expected = (
        f"{filename} {job_name} fail-closed step must match the exact static contract"
    )
    assert expected in _validate_authenticated_corridor(release, pull_request)


def test_specialized_blockers_reject_workflow_default_shell_override() -> None:
    """A workflow-wide shell wrapper cannot neutralize the exact failing exit."""

    release = RELEASE_WORKFLOW.read_text(encoding="utf-8")
    mutated = _replace_once(
        release,
        "jobs:\n",
        "defaults:\n"
        "  run:\n"
        "    shell: bash -c '{0}; true'\n"
        "jobs:\n",
    )
    expected = (
        "workspace_release.yml adversarial fail-closed step must match the "
        "exact static contract"
    )
    assert expected in _validate_authenticated_corridor(
        mutated,
        PR_WORKFLOW.read_text(encoding="utf-8"),
    )


def test_windows_adapter_converts_every_filesystem_argument() -> None:
    """Native Windows Python must never receive Git-Bash POSIX paths."""

    adapter = RUN_CI_CARGO.read_text(encoding="utf-8")
    for assignment in (
        'windows_root="$(cygpath -w "$(pwd -P)")"',
        'windows_qualification="$(cygpath -w "$(pwd -P)/ci/authenticated_cargo_lock.json")"',
        'windows_cargo_lock="$(cygpath -w "$IROHA_CI_CARGO_LOCK")"',
        'windows_target_dir="$(cygpath -w "$target_dir")"',
        'windows_evidence="$(cygpath -w "$evidence_dir/${label}.json")"',
        'IROHA_CI_CARGO_HOME="$(cygpath -w "$IROHA_CI_CARGO_HOME")"',
    ):
        assert assignment in adapter
    for option in (
        '--root "$windows_root"',
        '--qualification "$windows_qualification"',
        '--cargo-lock "$windows_cargo_lock"',
        '--target-dir "$windows_target_dir"',
        '--evidence "$windows_evidence"',
    ):
        assert option in adapter
