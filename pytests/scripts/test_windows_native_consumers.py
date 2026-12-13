"""Windows consumer selection, native host checks and serial libtest accounting."""

import re
import subprocess
import sys
import tomllib
from types import SimpleNamespace

import pytest

from scripts import windows_native_consumers as runner


def test_manual_workflow_runs_every_consumer_group():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    checkout = workflow.split("env: &native-checkout", 1)[1].split("with:", 1)[0]
    assert 'GIT_CONFIG_COUNT: "3"' in checkout
    for index, key in enumerate(("core.symlinks", "core.longpaths"), start=1):
        assert f"GIT_CONFIG_KEY_{index}: {key}" in checkout
        assert f'GIT_CONFIG_VALUE_{index}: "true"' in checkout
    job = workflow.split("\n  windows-consumer-runtime:", 1)[1]
    assert "env: *native-checkout" in job
    groups = re.findall(r"^ +group: \[([^\n]+)\]$", job, re.M)
    assert len(groups) == 1
    assert [name.strip() for name in groups[0].split(",")] == list(runner.GROUPS)
    assert "python scripts/windows_native_consumers.py --group ${{ matrix.group }}" in job
    assert "matrix.group == 'network'" in job and "run: *prepare-local-data" in job


def test_windows_packaging_tracks_the_candidate_and_its_imports():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    paths = workflow.split("\n  pull_request:\n    paths:\n", 1)[1].split("\n  workflow_dispatch:", 1)[0]
    for module in (
        "package_sorafs_cli_candidate",
        "check_sorafs_release_version_map",
        "sorafs_path_identity",
        "sorafs_evidence_sensitivity",
        "workspace_source_keeper_windows",
        "tests/package_sorafs_cli_candidate_test",
    ):
        assert paths.splitlines().count(f'      - "scripts/{module}.py"') == 1
    native = workflow.split("\n  native:", 1)[1].split("\n  workflow-storage:", 1)[0]
    assert "scripts/tests/package_sorafs_cli_candidate_test.py" in native


def test_native_workflow_checks_cli_library_tests_and_validates_serial_selections():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    check = workflow.split("\n  windows-consumer-check:", 1)[1].split("\n  windows-consumer-runtime:", 1)[0]
    packages = re.findall(r"-p (\w+)", check.split("cargo check --locked --tests", 1)[1])
    assert {"iroha_cli", "iroha_cli_lib"} <= set(packages)
    gas = workflow.split("- name: Require actual IVM SHA-NI", 1)[1].split("- name:", 1)[0]
    assert gas.index("unset IVM_REQUIRED_NATIVE_SHA256 IROHA_GAS_POLICY_TEST_CHILD") < gas.index("cargo test")
    assert "--test ivm_group_03 gas_bench_policy::" in gas
    assert "verify_result(GAS_BENCH_POLICY," in gas
    sdk = workflow.split("- name: Execute the actual Rust SDK", 1)[1].split("- name:", 1)[0]
    assert 'workflow_suites(windows=sys.platform == "win32")' in sdk
    assert "verify_result(suite," in sdk
    for step in (gas, sdk):
        assert "--test-threads=1 --format=pretty --color=never" in step


def passing_transcript(names):
    return (
        f"running {len(names)} tests\n"
        + "".join(f"test {name} ... ok\n" for name in names)
        + f"\ntest result: ok. {len(names)} passed; 0 failed; 0 ignored; "
        "0 measured; 5 filtered out; finished in 0.01s\n"
    )


def test_gas_policy_requires_the_isolated_parent_and_all_three_actual_cases():
    names = [
        "gas_bench_policy::policy_parser_requires_an_explicit_known_selection",
        "gas_bench_policy::scalar_policy_is_observed_and_runtime_does_not_override_it",
        "gas_bench_policy::environment_entry_refuses_invalid_policy_in_an_isolated_process",
    ]
    assert runner.verify_result(runner.GAS_BENCH_POLICY, passing_transcript(names)) == 3
    for name in names:
        with pytest.raises(ValueError, match="missing required passes"):
            runner.verify_result(runner.GAS_BENCH_POLICY, passing_transcript(names).replace(name, "other"))


def test_storage_requires_both_windows_custody_controls_only_on_windows():
    prefix = "workflow::storage::tests::"
    names = [f"{prefix}portable_{i}" for i in range(10)]
    names.extend([
        prefix + "original_journal_read_pins_native_name_through_both_read_boundaries",
        prefix + "file_runner_lease_retains_native_ancestry_after_all_stores_drop",
    ])
    windows = runner.workflow_suites(windows=True)["storage"]
    unix = runner.workflow_suites(windows=False)["storage"]
    assert runner.verify_result(windows, passing_transcript(names)) == 12
    for missing in names[-2:]:
        other = passing_transcript(names).replace(missing, prefix + "other")
        assert runner.verify_result(unix, other) == 12
        with pytest.raises(ValueError, match="missing required passes"):
            runner.verify_result(windows, other)
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(windows, passing_transcript(names[1:]))


def test_engine_requires_restart_secret_custody_and_both_continuations_but_allows_more_tests():
    prefix = "workflow::engine_tests::"
    names = [f"{prefix}case_{i}" for i in range(10)]
    names.extend([
        prefix + "a_secret_held_by_the_driver_never_reaches_the_durable_journal",
        prefix + "a_file_backed_workflow_resumes_in_a_new_process_without_resubmitting",
        prefix + "round_continuation_tests::first",
        prefix + "round_continuation_tests::second",
    ])
    suite = runner.workflow_suites(windows=True)["engine_tests"]
    assert runner.verify_result(suite, passing_transcript(names + [prefix + "extra"])) == 15
    for missing in names[-4:]:
        with pytest.raises(ValueError, match="missing required passes"):
            runner.verify_result(suite, passing_transcript(names).replace(missing, prefix + "other"))
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(suite, passing_transcript(names[1:]))


def test_windows_kubo_step_authenticates_archive_and_requires_both_real_runs():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    step = workflow.split("- name: Check real Kubo publication", 1)[1].split("- name:", 1)[0]
    assert "if: matrix.group == 'sorafs'" in step
    assert re.search(r"KUBO_WINDOWS_AMD64_SHA256: [0-9a-f]{64}\n", step)
    assert step.index("sha256sum --check --strict") < step.index("python -m zipfile -e")
    assert 'SORAFS_RUN_KUBO_INTEGRATION: "1"' in step
    assert "export SORAFS_KUBO_BIN=" in step
    assert "--ignored --exact --test-threads=1" in step
    kubo = {
        name
        for suite in runner.GROUPS["sorafs"]
        for name in suite.allowed_ignores
        if "::real_kubo_publication_" in name
    }
    assert len(kubo) == 2 and all(name in step for name in kubo)
    assert "test result: ok. 2 passed; 0 failed; 0 ignored;" in step


def test_cargo_selection_uses_existing_targets_and_features():
    crates = runner.ROOT / "crates"
    logs = set()
    for suites in runner.GROUPS.values():
        assert suites
        for suite in suites:
            directory = suite.package.removesuffix("_lib")
            manifest = tomllib.loads((crates / directory / "Cargo.toml").read_text(encoding="utf-8"))
            assert manifest["package"]["name"] == suite.package
            assert (suite.package, suite.target) not in logs
            logs.add((suite.package, suite.target))
            features = set(suite.features.split(",")) if suite.features else set()
            declared = manifest.get("features", {})
            assert features <= declared.keys()
            if suite.target == ("--lib",):
                assert "lib" in manifest or (crates / directory / "src/lib.rs").is_file()
            else:
                kind, name = suite.target
                target = next(t for t in manifest[kind.removeprefix("--")] if t["name"] == name)
                assert set(target.get("required-features", [])) <= features.union(declared.get("default", []))
            command = suite.command()
            assert command[:3] == ["cargo", "test", "--locked"]
            assert command[command.index("-p") + 1] == suite.package
            if features:
                assert command[command.index("--features") + 1] == suite.features
            options = command[command.index("--") + 1:]
            assert "--test-threads=1" in options
            assert set(suite.filters) <= set(options)
            assert suite.minimum and all(count >= 1 for count in suite.minimum.values())


def test_only_car_library_opts_into_ignored_streaming_qualification():
    selected = [s for suites in runner.GROUPS.values() for s in suites if "--include-ignored" in s.command()]
    assert [(s.package, s.target) for s in selected] == [("sorafs_car", ("--lib",))]
    assert selected[0].minimum["streaming_input::source::tests::planning_crosses_the_eager_directory_bound"] == 1
    assert not selected[0].allowed_ignores


def test_core_requires_distinct_path_spelling_and_directory_link_checks():
    core, = runner.GROUPS["core"]
    assert "canonical_evidence" in core.filters
    assert core.minimum["read_only_evidence_rejects_parent_directory_symlinks"] == 1
    assert core.minimum["read_only_evidence_rejects_relative_and_non_normal_paths"] == 1


def test_directory_barriers_and_replacement_controls_are_selected():
    core, = runner.GROUPS["core"]
    barriers = "kura::tests::native_mutation_directory_barriers::"
    assert barriers in core.filters and core.minimum[barriers] == 4
    assert "kura::tests::bound_prepend_rejects_unjournaled_replacement_marker_without_mutation" in core.filters
    cli, = runner.GROUPS["cli"]
    assert cli.minimum["native_relative_journal_reopens_and_serializes_the_original_lock"] == 1
    assert cli.minimum["authority_custody_rejects_symlinked_original"] == 1
    assert cli.minimum["authority_custody_rejects_extra_names_hardlinks_and_changed_originals"] == 1
    assert "soracloud::tests::windows_bundle_pack_snapshots_handles_and_atomically_replaces_existing_output" in cli.filters


def test_native_persistence_and_removal_groups_require_every_windows_case():
    core, = runner.GROUPS["core"]
    torii = next(s for s in runner.GROUPS["services"] if s.package == "iroha_torii")
    for suite, prefix, count in (
        (core, "streaming::tests::native_snapshot_", 2),
        (core, "da::shard_cursor::tests::native_journal_", 2),
        (core, "sumeragi::artifact_read::tests::windows_path_original_", 2),
        (torii, "zk_attachments::tests::exact_", 3),
    ):
        assert prefix in suite.filters
        assert suite.minimum[prefix] == count
    assert "native_checkpoint_cleanup_retries_post_close_failure_before_rescan_and_new_insert" in core.filters
    assert "noncanonical_publication_fails_before_any_path_mutation" in core.filters
    assert "native_artifact_publication_syncs_parent_and_preserves_exact_retry" in torii.filters
    cli, = runner.GROUPS["cli"]
    assert "commands::taikai::tests::policy_" in cli.filters
    assert "native_windows_cli_does_not_offer_unix_host_reset_commands" in cli.filters
    assert cli.minimum["policy_artifact_writer_replaces_existing_output_on_windows"] == 1
    assert cli.minimum["policy_artifact_writer_rejects_windows_reparse_target"] == 1


def test_node_cli_requires_original_receipts_and_both_proof_flows():
    node = {suite.target: suite for suite in runner.GROUPS["sorafs"] if suite.package == "sorafs_node"}
    binary = node[("--bin", "sorafs-node")]
    for prefix in ("preseed_receipt_publication_", "windows_preseed_", "windows_offline_files_"):
        assert binary.minimum[prefix] == 2
    pins = node[("--test", "pin_workflows")]
    assert pins.minimum["preseed_session_holds_all_locks_and_exact_rerun_is_idempotent"] == 1
    assert pins.minimum["sorafs_node_cli_ingest_por_"] == 2


# Real native tools may write to inherited stdout while a test is running.
# Daemon and TestNetwork diagnostics can also arrive after libtest prints ok.
OUTPUT = """    Finished test profile
running 3 tests
test custody::acl ... processed file: C:\\file
Successfully processed 1 files; Failed processing 0 files
ok
test custody::junction ... ok
TEST_NETWORK peer dir peer_a -> peer_a
test probe ... ignored, child entry invoked by its parent

test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 5 filtered out; finished in 0.42s
"""
SUITE = runner.Suite(
    "consumer", ("acl", "junction"), minimum={"custody::": 2}, allowed_ignores=("probe",)
)


def test_known_child_probe_earns_no_pass_and_native_diagnostics_are_retained():
    assert runner.verify_result(SUITE, OUTPUT) == 2
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(runner.Suite("consumer", ("probe",), allowed_ignores=("probe",)), OUTPUT)


@pytest.mark.parametrize(("group", "module", "probe", "parent"), [
    ("network", "fslock_ports::port_lease::tests::", "lease_child",
     "cross_process_unbound_lease_and_abrupt_exit_release"),
    ("network", "windows_process::tests::", "process_child",
     "original_child_changes_from_alive_to_dead_even_with_exit_code_259"),
    ("network", "shutdown_tests::", "peer_shutdown_child_fixture",
     "native_shutdown_closes_original_input_and_waits_for_clean_exit"),
    ("services", "input_close::tests::", "stdin_shutdown_child_fixture",
     "actual_child_stdin_data_and_original_pipe_close_drive_shutdown"),
    ("cli", "taira_dataspace_deploy::windows::refresh::tests::", "refresh_crash_child",
     "real_crashes_recover_each_durable_state_without_fresh_journal_adoption"),
])
def test_child_entry_cannot_be_counted_as_a_parent_pass(group, module, probe, parent):
    child = module + probe
    suite, = (s for s in runner.GROUPS[group] if child in s.allowed_ignores)
    assert suite.minimum[parent] == 1
    assert any(selector in module for selector in suite.filters)
    focused = runner.Suite(
        suite.package, (module,), minimum={parent: 1}, allowed_ignores=suite.allowed_ignores,
    )
    output = f"""running 2 tests
test {module}{parent} ... ok
test {child} ... ignored, invoked by parent

test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.28s
"""
    assert runner.verify_result(focused, output) == 1
    stale = output.replace("ignored, invoked by parent", "ok").replace(
        "1 passed; 0 failed; 1 ignored", "2 passed; 0 failed; 0 ignored"
    )
    with pytest.raises(ValueError, match=child):
        runner.verify_result(focused, stale)
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(focused, output.replace(parent, "other"))


def test_unfiltered_suite_cannot_be_satisfied_by_matching_only_its_required_subsets():
    suite = runner.Suite("consumer", minimum={"custody::": 2}, allowed_ignores=("probe",))
    with pytest.raises(ValueError, match="unfiltered suite"):
        runner.verify_result(suite, OUTPUT)
    assert runner.verify_result(suite, OUTPUT.replace("5 filtered", "0 filtered")) == 2


@pytest.mark.parametrize("transcript", [
    "",
    OUTPUT * 2,
    OUTPUT.replace("running 3", "running 4"),
    OUTPUT.replace("2 passed", "1 passed"),
    OUTPUT.replace("junction", "acl"),
    OUTPUT.replace("junction", "other"),
    OUTPUT.replace("custody::junction", "another::junction"),
    OUTPUT.replace("probe", "unexpected"),
    OUTPUT.replace("junction ... ok", "junction ... ignored"),
    OUTPUT.replace("junction ... ok", "junction ... FAILED\nok"),
    OUTPUT.replace("junction ... ok", "junction ... "),
    OUTPUT.replace("junction ... ok", "junction ... skipped"),
    OUTPUT.replace("test result: ok", "test result: FAILED"),
    "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s\n",
])
def test_empty_incomplete_failed_ignored_and_misselected_runs_are_refused(transcript):
    with pytest.raises(ValueError):
        runner.verify_result(SUITE, transcript)


@pytest.mark.parametrize("defect", ["platform", "rustc", "cargo", "target"])
def test_foreign_host_or_target_is_refused_before_testing(tmp_path, monkeypatch, defect):
    monkeypatch.setattr(runner, "sys", SimpleNamespace(platform="linux" if defect == "platform" else "win32"))
    monkeypatch.setenv("CARGO_BUILD_TARGET", "other" if defect == "target" else runner.HOST)

    def version(command, **kwargs):
        return f"host: {'other' if command[0] == defect else runner.HOST}\n"

    monkeypatch.setattr(runner.subprocess, "check_output", version)
    monkeypatch.setattr(runner.subprocess, "run", lambda *args, **kwargs: pytest.fail("unexpected Cargo test"))
    with pytest.raises(SystemExit) as failure:
        runner.main(["--log-dir", str(tmp_path)])
    assert failure.value.code == 2


@pytest.mark.parametrize(("exit_code", "complete"), [(0, True), (101, True), (0, False)])
def test_serial_runner_retains_logs_and_continues_after_failure(tmp_path, monkeypatch, exit_code, complete):
    monkeypatch.setattr(runner, "sys", SimpleNamespace(platform="win32", stderr=sys.stderr))
    monkeypatch.setattr(runner, "GROUPS", {"one": (SUITE,), "two": (runner.Suite("other"),)})
    inherited = (
        "SORAFS_NODE_SKIP_INGEST_TESTS", "IROHA_TEST_WINDOWS_RELATIVE_JOURNAL",
        "IROHA_TEST_WINDOWS_REFRESH_ROOT", "IROHA_TEST_WINDOWS_REFRESH_STEP",
        "IROHA_TEST_RELEASE_CACHE_CONTROL", "IROHA_TEST_NETWORK_LIVENESS_CHILD",
        "IROHA_TEST_PEER_SHUTDOWN_CHILD", "IROHAD_INPUT_CLOSE_TEST_CHILD",
        "IROHA_PORT_LEASE_TEST_ROOT", "IROHA_PORT_LEASE_TEST_MODE", "IROHA_PORT_LEASE_TEST_PORT",
    )
    for key in inherited:
        monkeypatch.setenv(key, "1")
    monkeypatch.delenv("CARGO_BUILD_TARGET", raising=False)
    monkeypatch.setattr(runner.subprocess, "check_output", lambda *args, **kwargs: f"host: {runner.HOST}\n")
    second = ("running 1 test\ntest example ... ok\n\n"
              "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n")
    first = OUTPUT if complete else "incomplete\n"
    executed = []

    def execute(command, *, cwd, env, stdout, stderr):
        assert cwd == runner.ROOT
        assert stderr == subprocess.STDOUT
        assert not set(inherited).intersection(env)
        assert env["CARGO_BUILD_TARGET"] == runner.HOST
        executed.append(command)
        output = first if command == SUITE.command() else second
        stdout.write(output.replace("\n", "\r\n").encode())
        return subprocess.CompletedProcess(command, exit_code if command == SUITE.command() else 0)

    monkeypatch.setattr(runner.subprocess, "run", execute)
    result = runner.main(["--group", "one", "--group", "two", "--group", "one", "--log-dir", str(tmp_path)])
    assert result == int(exit_code != 0 or not complete)
    assert executed == [SUITE.command(), runner.Suite("other").command()]
    assert (tmp_path / "consumer-lib.log").read_text() == first
    assert (tmp_path / "other-lib.log").read_text() == second
    assert (tmp_path / "rustc.log").read_text() == (tmp_path / "cargo.log").read_text() == f"host: {runner.HOST}\n"
