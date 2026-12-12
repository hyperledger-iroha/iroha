#!/usr/bin/env python3
"""Execute the Windows filesystem consumer component suites on a native MSVC host.

The selectors below are libtest substring filters, so one matching test cannot
stand in for an entire set of missing filters. Known child probes, benchmarks
and external qualification cases remain visible as ignores and earn no passes.
These checks do not launch a network or authenticate installed release packages.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass, field
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
HOST = "x86_64-pc-windows-msvc"


@dataclass(frozen=True)
class Suite:
    """One Cargo test image with optional selection and required Windows controls."""

    package: str
    filters: tuple[str, ...] = ()
    target: tuple[str, ...] = ("--lib",)
    features: str = ""
    minimum: dict[str, int] = field(default_factory=dict)
    allowed_ignores: tuple[str, ...] = ()
    include_ignored: bool = False

    def command(self) -> list[str]:
        args = ["cargo", "test", "--locked", "--color=never", "-p", self.package, *self.target]
        if self.features:
            args.extend(["--features", self.features])
        args.extend(["--", "--color=never", "--format=pretty", "--test-threads=1"])
        if self.include_ignored:
            args.append("--include-ignored")
        return [*args, *self.filters]


# The native workflow also checks these selections on its other hosts. Use the
# same serial libtest accounting there, including the platform-specific cases.
GAS_BENCH_POLICY = Suite(
    "ivm",
    ("gas_bench_policy::",),
    target=("--test", "ivm_group_03"),
    minimum={
        "gas_bench_policy::policy_parser_requires_an_explicit_known_selection": 1,
        "gas_bench_policy::scalar_policy_is_observed_and_runtime_does_not_override_it": 1,
        "gas_bench_policy::environment_entry_refuses_invalid_policy_in_an_isolated_process": 1,
    },
)


def workflow_suites(*, windows: bool) -> dict[str, Suite]:
    """Required SDK storage and engine passes in the native workflow logs."""
    storage = {"workflow::storage::tests::": 12}
    if windows:
        storage.update({
            "workflow::storage::tests::original_journal_read_pins_native_name_through_both_read_boundaries": 1,
            "workflow::storage::tests::file_runner_lease_retains_native_ancestry_after_all_stores_drop": 1,
        })
    return {
        "storage": Suite("iroha", ("workflow::storage::",), minimum=storage),
        "engine_tests": Suite(
            "iroha",
            ("workflow::engine_tests::",),
            minimum={
                "workflow::engine_tests::": 14,
                "workflow::engine_tests::round_continuation_tests::": 2,
                "workflow::engine_tests::a_secret_held_by_the_driver_never_reaches_the_durable_journal": 1,
                "workflow::engine_tests::a_file_backed_workflow_resumes_in_a_new_process_without_resubmitting": 1,
            },
        ),
    }


GROUPS = {
    "core": (
        Suite(
            "iroha_core",
            (
                "canonical_evidence",
                "kura::fastpq_artifact_store::",
                "query::native_context_archive::",
                "query::finalized_archive_fs::windows::tests::",
                "native_checkpoint_cleanup_retries_post_close_failure_before_rescan_and_new_insert",
                "noncanonical_publication_fails_before_any_path_mutation",
                "streaming::tests::native_snapshot_",
                "da::shard_cursor::tests::native_journal_",
                "sumeragi::artifact_read::tests::windows_path_original_",
                "receiver_snapshot::fastpq_source_archive",
                "kura::native_",
                "kura::membership_storage::",
                "kura_native_directory_sync_",
                "native_tree_snapshot_",
                "kura::tests::native_generic_session_tests::",
                "kura::tests::native_mutation_directory_barriers::",
                "kura::tests::bound_prepend_rejects_unjournaled_replacement_marker_without_mutation",
                "pipeline",
                "geometry",
                "state::tiered",
                "private_settlement::sidecar_store::",
                "iso_bridge::reference_data::tests::",
            ),
            features="bench,iroha-core-tests",
            minimum={
                "canonical_evidence_read_only_fs::tests::": 5,
                "read_only_evidence_native_": 6,
                "read_only_evidence_rejects_parent_directory_symlinks": 1,
                "read_only_evidence_rejects_relative_and_non_normal_paths": 1,
                "query::finalized_archive_fs::windows::tests::": 14,
                "streaming::tests::native_snapshot_": 2,
                "da::shard_cursor::tests::native_journal_": 2,
                "sumeragi::artifact_read::tests::windows_path_original_": 2,
                "kura_native_directory_sync_": 2,
                "native_tree_snapshot_": 2,
                "kura::tests::native_generic_session_tests::": 2,
                "kura::tests::native_mutation_directory_barriers::": 4,
                "native_atomic_geometry_": 3,
                "native_configured_catalog_": 3,
                "kura::native_bound_progress_transaction::tests::": 19,
                "kura::native_sidecar_transaction::tests::": 28,
                "kura::fastpq_artifact_store::tests::native_": 7,
                "kura::membership_storage::tests::native_original_": 2,
                "interruption_after_native_rename_retries_the_same_single_link_original": 1,
                "sidecar_custody_windows_retains_no_delete_sharing_for_root_and_lock": 1,
                "sidecar_store::tests::crash::": 6,
                "windows_dataset_": 2,
            },
            allowed_ignores=("state::tiered::tests::manifest_bytes_at_taira_scale",),
        ),
    ),
    "cli": (
        Suite(
            "iroha_cli_lib",
            (
                "transaction_load::output::",
                "billing",
                "commands::sorafs::toolkit::validation::",
                "commands::sorafs::native_files_windows::",
                "commands::taikai::tests::policy_",
                "native_windows_cli_does_not_offer_unix_host_reset_commands",
                "operator_key::windows::",
                "onboarding_token",
                "taira::onboarding::",
                "taira_dataspace_deploy::",
                "taira::inrou_platform_tests::",
                "native_inrou_qualification_",
                "soracloud::tests::windows_bundle_pack_snapshots_handles_and_atomically_replaces_existing_output",
                "native_taira_",
                "nexus::private_settlement_online_auditor::",
                "bridge::retained_network::",
            ),
            minimum={
                "transaction_load::output::native_windows::tests::": 8,
                "billing_proof_original_handle_excludes_writers_and_name_replacement": 1,
                "release_seed_rejects_inherited_windows_access_without_repair": 1,
                "onboarding_token_file_rejects_inherited_windows_permissions": 1,
                "commands::sorafs::native_files_windows::tests::": 14,
                "policy_artifact_writer_replaces_existing_output_on_windows": 1,
                "policy_artifact_writer_rejects_windows_reparse_target": 1,
                "operator_key::windows::tests::": 10,
                "taira_dataspace_deploy::windows::refresh::tests::": 10,
                "real_crashes_recover_each_durable_state_without_fresh_journal_adoption": 1,
                "native_relative_journal_reopens_and_serializes_the_original_lock": 1,
                "authority_custody_rejects_symlinked_original": 1,
                "authority_custody_rejects_extra_names_hardlinks_and_changed_originals": 1,
                "taira_dataspace_deploy::profile::windows_tests::": 3,
                "taira::inrou_platform_tests::": 2,
                "native_inrou_qualification_": 8,
                "native_taira_": 9,
                "private_settlement_online_auditor::windows_private_file_tests::": 3,
                "bridge::retained_network::windows_tests::": 7,
            },
            allowed_ignores=("taira_dataspace_deploy::windows::refresh::tests::refresh_crash_child",),
        ),
    ),
    "network": (
        Suite(
            "iroha_test_network",
            (
                "release_contract::tests::",
                "resolved_program::tests::",
                "development_process::tests::",
                "retained_genesis::tests::",
                "fslock_ports::",
                "windows_process::tests::",
                "shutdown_tests::",
                "tests::release_prebuilt_",
                "tests::release_source_contract_",
                "tests::developer_tool_selection_",
                "tests::workspace_fingerprint_",
                "tests::fingerprint_with_build_args_",
            ),
            minimum={
                "genuine_publication_selects_all_four_exact_native_names": 1,
                "native_ordinary_and_verbatim_spellings_are_each_preserved_without_alias_fallback": 1,
                "cached_selection_and_unlaunched_command_retain_complete_contract": 1,
                "cancelled_wait_and_destroyed_runtime_keep_qualified_original_until_eof": 1,
                "public_port_api_retains_deref_display_and_block_geometry": 1,
                "cross_process_unbound_lease_and_abrupt_exit_release": 1,
                "native_directory_and_lease_acl_drift_are_errors_not_contention": 1,
                "native_junction_namespace_and_inherited_private_root_are_refused": 1,
                "native_os_namespace_ignores_forged_environment_and_read_only_source": 1,
                "windows_process::tests::": 3,
                "original_child_changes_from_alive_to_dead_even_with_exit_code_259": 1,
                "shutdown_tests::native_": 4,
                "native_shutdown_closes_original_input_and_waits_for_clean_exit": 1,
            },
            allowed_ignores=(
                "fslock_ports::port_lease::tests::lease_child",
                "windows_process::tests::process_child",
                "shutdown_tests::peer_shutdown_child_fixture",
            ),
        ),
    ),
    "services": (
        Suite(
            "iroha_torii",
            (
                "webhook::",
                "secure_file_metadata::tests::",
                "zk_attachments::tests::exact_",
                "native_artifact_publication_syncs_parent_and_preserves_exact_retry",
                "sorafs::gateway::compliance::",
                "iso20022_bridge::tests::persisted_record_reader_",
                "iso20022_bridge::tests::durable_store_",
                "iso20022_bridge::tests::durable_directory_",
                "iso20022_bridge::tests::runtime_prepares_identity_",
                "private_settlement::runtime_startup_tests::",
                "private_settlement::governed_sidecar_store_config_tests::",
            ),
            minimum={
                "webhook::windows::tests::": 15,
                "zk_attachments::tests::exact_": 3,
                "compliance::native_windows::tests::": 5,
                "strict_startup_retains_original_signers_and_exclusive_store_custody": 1,
                "strict_startup_rejects_invalid_durable_store_root": 1,
                "persisted_record_reader_enforces_the_open_file_byte_limit": 1,
            },
        ),
        Suite(
            "irohad_lib",
            (
                "input_close::tests::",
                "runtime_credential::tests::",
                "sorafs_repair_source::tests::",
                "sorafs_native_software_signers::tests::",
                "sorafs_provider_ingest_runtime::native_software::tests::",
            ),
            minimum={
                "input_close::tests::": 5,
                "actual_child_stdin_data_and_original_pipe_close_drive_shutdown": 1,
                "sorafs_repair_source::tests::native_repair_": 2,
                "windows_native_signer_refuses_inherited_dacl_reparse_and_competing_writer": 1,
                "native_checkpoint_windows_ownership_denies_write_delete_and_reopen_can_recover": 1,
            },
            allowed_ignores=("input_close::tests::stdin_shutdown_child_fixture",),
        ),
        Suite(
            "iroha_telemetry",
            features="event-exporter,dev-telemetry",
            minimum={
                "integrity::windows::tests::": 13,
                "dev::tests::native_output_": 2,
                "dev::tests::recovery_": 2,
                "ws::tests::unavailable_collector_does_not_block_exporter_startup": 1,
            },
        ),
    ),
    "sccp": (
        Suite(
            "iroha_sccp_wallet",
            ("journal::tests::", "pure::evm::tests::"),
            minimum={
                "journal::tests::windows_journal_": 2,
                "native_key_loader_rejects_inherited_windows_access_without_repair": 1,
                "discovery_hint_resumes_bounded_pages_but_corruption_never_changes_original_custody": 1,
                "root_accepts_relative_and_existing_dot_paths_without_creating_missing_parents": 1,
            },
            allowed_ignores=("journal::tests::relative_root_child",),
        ),
        Suite("iroha_sccp_rpc", ("endpoints::tests::",), minimum={"native_secret_header_": 3}),
    ),
    "sdk": (
        Suite(
            "iroha_js_host",
            ("secure_private_fs::",),
            minimum={
                "secure_private_fs::tests::windows_": 6,
                "windows_directory_chain_pins_the_volume_root_once_for_both_drive_spellings": 1,
                "secure_private_fs::tests::validates_paths_and_bounds": 1,
            },
        ),
    ),
    "sorafs": (
        Suite(
            "sorafs_car",
            features="cli",
            minimum={
                "directory_plan_windows_tests::": 20,
                "directory_sink_windows::tests::": 15,
                "taikai::tests::native_": 3,
                "streaming_input::source::tests::planning_crosses_the_eager_directory_bound": 1,
            },
            include_ignored=True,
        ),
        Suite(
            "sorafs_car",
            target=("--bin", "sorafs_manifest_builder"),
            features="cli",
            minimum={"council_key_windows::tests::": 8, "output_fs::windows_tests::": 3},
        ),
        Suite(
            "sorafs_car",
            target=("--bin", "sorafs_fetch"),
            features="cli",
            minimum={"staged_output_windows_tests::": 2},
        ),
        Suite(
            "sorafs_orchestrator",
            features="local-quic-proxy",
            minimum={
                "moderation_runner::tests::native_models_": 11,
                "moderation_provenance::native::tests::": 17,
                "moderation_provenance::codec_tests::signed_entries_roundtrip_and_publication_obeys_reader_limits": 1,
                "proxy::bridge_files_windows::tests::": 6,
            },
            allowed_ignores=("soranet::tests::selection_benchmark::benchmark_route_selection",),
        ),
        Suite(
            "sorafs_orchestrator",
            target=("--bin", "sorafs_cli"),
            minimum={
                "moderation_signing_key_windows::tests::": 9,
                "moderation_signing_key_private_file_preserves_shared_parser": 1,
                "bundle_emits_supervised_artifacts": 2,
                "fetch_spool::windows::tests::": 3,
            },
        ),
        Suite(
            "sorafs_orchestrator",
            target=("--test", "orchestrator_parity"),
            minimum={"rust_orchestrator_fetch_suite_is_deterministic": 1},
        ),
        Suite(
            "sorafs_orchestrator",
            target=("--test", "sorafs_cli"),
            minimum={
                "storage_prepare_composes_large_directory_and_rejects_late_asset_substitution": 1,
                "ci_sample_fixtures_are_consistent": 1,
                "deploy_": 5,
                "pdp_submit_rejects_": 4,
                "reputation_fetch_outputs_provider_": 2,
                "reputation_snapshot_fetches_latest_and_writes_output": 1,
                "reputation_watch_fetches_events_with_cursor_and_writes_summary": 1,
            },
        ),
        Suite(
            "sorafs_node",
            minimum={
                "governance_rooted_fs::windows_two_slot_tests::": 6,
                "checkpoint_cache_windows_": 3,
                "windows_open_retains_the_reparse_entry_instead_of_its_target": 1,
                "rooted_file_open_rejects_reparse_point": 1,
                "checkpoint_writer_reopens_and_preserves_custody_across_processes": 1,
            },
            allowed_ignores=(
                "durable_transaction_forwarder::tests::checkpoint_writer_process_probe",
                "governance_service::tests::real_kubo_publication_ipns_restart_and_tamper_lane",
                "governance_service::tests::real_kubo_publication_signed_head_restart_and_tamper_lane",
            ),
        ),
        Suite(
            "sorafs_node",
            target=("--bin", "sorafs-node"),
            minimum={
                "sparse_taira_scale_inventory_stays_metadata_only": 1,
                "preseed_receipt_publication_": 2,
                "windows_preseed_": 2,
                "windows_offline_files_": 2,
                "bounded_por_file_reader_accepts_boundary_and_rejects_one_over": 1,
            },
        ),
        Suite(
            "sorafs_node",
            target=("--test", "pin_workflows"),
            minimum={
                "sorafs_node_cli_ingest_and_export_roundtrip": 1,
                "preseed_session_holds_all_locks_and_exact_rerun_is_idempotent": 1,
                "sorafs_node_cli_ingest_por_": 2,
                "persisted_site_corruption_remains_quarantined_after_restart": 1,
            },
            allowed_ignores=("publication_roundtrip::sora_cars_release_car_roundtrips_real_provider_storage",),
        ),
    ),
}


def verify_result(suite: Suite, output: str) -> int:
    """Reconcile one serial libtest transcript with its required passing cases."""
    runs = re.findall(r"^running (\d+) tests?$", output, re.M)
    summaries = re.findall(
        r"^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; 0 measured; "
        r"(\d+) filtered out; finished in \d+(?:\.\d+)?s$",
        output,
        re.M,
    )
    if len(runs) != 1 or len(summaries) != 1 or output.count("test result:") != 1:
        raise ValueError("expected one successful libtest run")
    pass_count, ignore_count, filtered = map(int, summaries[0])
    if filtered and not suite.filters:
        raise ValueError("an unfiltered suite omitted tests")
    # Native children (notably icacls) and background services can write
    # before or after a status. Require one unambiguous status per case.
    cases = re.findall(
        r"^test (\S+) \.\.\. (.*?)(?=^test (?:\S+ \.\.\. |result: )|\Z)", output, re.M | re.S
    )
    passed = set()
    ignored = set()
    for name, body in cases:
        statuses = re.findall(r"^(ok|FAILED|skipped|ignored(?:, [^\n]+)?)$", body, re.M)
        if statuses == ["ok"] and name not in suite.allowed_ignores:
            passed.add(name)
        elif len(statuses) == 1 and statuses[0].startswith("ignored") and name in suite.allowed_ignores:
            ignored.add(name)
        else:
            raise ValueError(f"missing pass or unexpected ignore for {name}")
    if (
        not passed
        or len(cases) != int(runs[0])
        or len(passed | ignored) != len(cases)
        or (len(passed), len(ignored)) != (pass_count, ignore_count)
    ):
        raise ValueError("empty, duplicate or inconsistent libtest results")
    required = dict.fromkeys(suite.filters, 1) | suite.minimum
    missing = [key for key, count in required.items() if sum(key in case for case in passed) < count]
    if missing:
        raise ValueError(f"missing required passes for {', '.join(missing)}")
    return len(passed)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--group", choices=GROUPS, action="append", help="repeat to combine groups, defaults to all")
    parser.add_argument("--log-dir", type=Path, default=ROOT / "target/platform-consumers")
    args = parser.parse_args(argv)
    if sys.platform != "win32":
        parser.error("run with native Windows Python on the MSVC host")
    args.log_dir.mkdir(parents=True, exist_ok=True)
    for tool in ("rustc", "cargo"):
        version = subprocess.check_output([tool, "-vV"], cwd=ROOT, text=True)
        (args.log_dir / f"{tool}.log").write_text(version, encoding="utf-8")
        if f"host: {HOST}" not in version.splitlines():
            parser.error(f"{tool} must be native {HOST}")
    if os.environ.get("CARGO_BUILD_TARGET", HOST) != HOST:
        parser.error(f"CARGO_BUILD_TARGET must be {HOST} when set")
    env = os.environ.copy()
    # A user-level Cargo config may otherwise silently select a cross target.
    env["CARGO_BUILD_TARGET"] = HOST
    # Start each test as its parent. Only that parent may select a child
    # process fixture, its working directory or the injected crash point.
    for key in (
        "IROHA_TEST_RELEASE_CACHE_CONTROL",
        "IROHA_TEST_NETWORK_LIVENESS_CHILD",
        "IROHA_TEST_PEER_SHUTDOWN_CHILD",
        "IROHAD_INPUT_CLOSE_TEST_CHILD",
        "IROHA_PORT_LEASE_TEST_ROOT",
        "IROHA_PORT_LEASE_TEST_MODE",
        "IROHA_PORT_LEASE_TEST_PORT",
        "IROHA_TEST_WINDOWS_RELATIVE_JOURNAL",
        "IROHA_TEST_WINDOWS_REFRESH_ROOT",
        "IROHA_TEST_WINDOWS_REFRESH_STEP",
        "SORAFS_NODE_SKIP_INGEST_TESTS",
    ):
        env.pop(key, None)
    failed = False
    for group in dict.fromkeys(args.group or GROUPS):
        for suite in GROUPS[group]:
            log = args.log_dir / f"{suite.package}-{'-'.join(suite.target).lstrip('-')}.log"
            command = suite.command()
            print(f"{' '.join(command)} -> {log}", flush=True)
            with log.open("wb") as stream:
                result = subprocess.run(command, cwd=ROOT, env=env, stdout=stream, stderr=subprocess.STDOUT)
            try:
                result.check_returncode()
                count = verify_result(suite, log.read_text(encoding="utf-8", errors="replace"))
            except (ValueError, subprocess.CalledProcessError) as error:
                print(f"{log}: {error}", file=sys.stderr, flush=True)
                failed = True
            else:
                print(f"{log}: {count} passed", flush=True)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
