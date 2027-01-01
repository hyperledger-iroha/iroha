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
import stat
import subprocess
import sys
import tempfile

if __package__:
    from . import compute_workspace_source_manifest as source_manifest
else:
    import compute_workspace_source_manifest as source_manifest

ROOT = Path(__file__).resolve().parents[1]
HOST = "x86_64-pc-windows-msvc"
SWIFT_LINK = "IrohaSwift/NoritoBridge.xcframework"
SWIFT_TARGET = "../dist/NoritoBridge.xcframework"


def check_link_creation() -> None:
    """Probe the active user's real temporary filesystem before invoking Cargo."""
    with tempfile.TemporaryDirectory(prefix="iroha-link-check-") as temporary:
        root = Path(temporary)
        (root / "file").write_bytes(b"native-link-probe")
        (root / "directory").mkdir()
        for name in ("file", "directory"):
            link = root / f"{name}-link"
            try:
                link.symlink_to(name, target_is_directory=name == "directory")
            except OSError as error:
                if getattr(error, "winerror", None) == 1314:
                    raise ValueError(
                        f"Windows denied {name} symlink creation in {root.parent} (error 1314). "
                        "Enable Developer Mode or use a runner with the Create symbolic links right."
                    ) from error
                raise
            if not link.is_symlink() or os.readlink(link) != name or not link.samefile(root / name):
                raise ValueError(f"native {name} symlink did not resolve to its original in {root.parent}")


def check_checkout_link(root: Path) -> None:
    """Require the exact Git entry and native link, even when the generated output is absent."""
    link = source_manifest._source_io_path(root / SWIFT_LINK)
    parent = link.parent.lstat()
    if (not stat.S_ISDIR(parent.st_mode)
            or getattr(parent, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError(f"expected a direct checkout directory at {link.parent}")
    if not link.is_symlink() or os.readlink(link) != str(Path(SWIFT_TARGET)):
        raise ValueError(
            f"expected a native link at {SWIFT_LINK} pointing to {SWIFT_TARGET}. "
            "On Windows use Git for Windows with core.symlinks=true on local NTFS. "
            "A WSL share can expose a different reparse tag."
        )
    entry = subprocess.check_output(
        source_manifest._git_command(root, "ls-files", "--stage", "-z", "--", SWIFT_LINK),
        cwd=root,
        env=source_manifest._git_read_only_environment(),
    )
    header, _, name = entry.partition(b"\t")
    match = re.fullmatch(rb"120000 ([0-9a-f]{40}|[0-9a-f]{64}) 0", header)
    if not match or name != SWIFT_LINK.encode("ascii") + b"\0":
        raise ValueError(f"expected a single stage-zero Git symlink at {SWIFT_LINK}")
    # Compare the known Git bytes without loading a potentially oversized indexed object.
    target = SWIFT_TARGET.encode("ascii")
    expected = source_manifest._git_blob_hasher("sha1" if len(match[1]) == 40 else "sha256", len(target))
    expected.update(target)
    if match[1] != expected.hexdigest().encode("ascii"):
        raise ValueError(f"unexpected Git target for {SWIFT_LINK}, expected {SWIFT_TARGET}")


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


def sdk_suites(*, windows: bool) -> tuple[Suite, Suite]:
    """Require separate libtest transcripts from the SDK and its workflow owner."""
    keys = {
        "config::private_key_file::tests::canonical_private_key_loads_on_every_native_platform": 1,
        "config::private_key_file::tests::native_key_parse_errors_never_echo_key_material": 1,
    }
    workflow = {
        "workflow::storage::tests::": 12,
        "workflow::engine_tests::": 14,
        "workflow::engine_tests::round_continuation_tests::": 2,
        "workflow::engine_tests::a_secret_held_by_the_driver_never_reaches_the_durable_journal": 1,
        "workflow::engine_tests::a_file_backed_workflow_resumes_in_a_new_process_without_resubmitting": 1,
        "workflow::contract::tests::": 11,
        "workflow::error::tests::": 2,
        "workflow::file_test::file_tests_share_the_limit_and_release_capacity_on_drop": 1,
        "workflow::journal::original_writer_error_tests::": 1,
        "workflow::journal_tests::": 16,
        "workflow::scenario_tests::": 2,
        "workflow::testing::tests::": 3,
    }
    if windows:
        workflow.update({
            "workflow::storage::tests::original_journal_read_pins_native_name_through_both_read_boundaries": 1,
            "workflow::storage::tests::file_runner_lease_retains_native_ancestry_after_all_stores_drop": 1,
        })
    else:
        keys.update({
            "config::private_key_file::tests::native_key_reader_accepts_only_private_canonical_single_link_files": 1,
            "config::private_key_file::tests::native_key_reader_rejects_path_replacement_while_holding_original_file": 1,
        })
        workflow.update({
            "workflow::storage::tests::original_journal_read_refuses_late_absence_and_equal_byte_substitution": 1,
            "workflow::storage::tests::missing_workflow_under_displaced_root_is_unavailable_not_absent": 1,
        })
    return (
        Suite("iroha", ("config::private_key_file::tests::",), minimum=keys),
        Suite(
            "iroha_payment",
            ("workflow::",),
            minimum=workflow,
            allowed_ignores=(
                "workflow::journal_tests::regenerate_canonical_byte_vectors",
                "workflow::scenario_tests::regenerate_state_machine",
            ),
        ),
    )


GROUPS = {
    "core": (
        Suite(
            "iroha_core",
            (
                "canonical_evidence",
                "kura::fastpq_artifact_store::",
                "query::native_context_archive::",
                "query::finalized_archive_fs::windows::tests::",
                "query::provider_ingest_finalized::tests::",
                "query::reputation_finalized::tests::",
                "query::stream_token_gateway::",
                "native_finalized_archive_root_",
                "query::provider_ingest_finalized::tests::archive_is_single_writer",
                "provider_prepared_plan_refuses_directory_substitution_before_publication",
                "native_checkpoint_cleanup_retries_post_close_failure_before_rescan_and_new_insert",
                "noncanonical_publication_fails_before_any_path_mutation",
                "streaming::tests::native_snapshot_",
                "da::shard_cursor::tests::native_journal_",
                "sumeragi::artifact_read::tests::windows_path_original_",
                "sumeragi::records::tests::",
                "sumeragi::durable_artifact::tests::",
                "sumeragi::bodies::tests::",
                "sumeragi::node::replay::check::crash_tests::",
                "sumeragi::node::replay::check::tests::inventory_checks_the_locked_root_and_reads_nested_namesakes",
                "snapshot::checkpoint_pending::tests::",
                "snapshot::checkpoint_store::tests::",
                "snapshot::native_snapshot_moves_keep_exact_artifacts_and_refuse_occupied_names",
                "snapshot::tests::bound_generation_rejects_same_byte_directory_substitution",
                "kura::checkpoint_prefix::tests::",
                "kura::tests::sidecar_physical_",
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
                "named_descriptor_and_fixed_owner_commitments_are_exact_local_work",
                "state::tests::configured_lane_catalog_",
                "state::tests::restored_runtime_rejects_unjournaled_primary_identity_without_storage_mutation",
                "state::tests::tiered_startup_failure_does_not_create_kura_lane_storage",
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
                "query::finalized_archive_fs::windows::tests::": 15,
                "streaming::tests::native_snapshot_": 2,
                "da::shard_cursor::tests::native_journal_": 2,
                "sumeragi::artifact_read::tests::windows_path_original_": 2,
                "sumeragi::records::tests::": 24,
                "sumeragi::durable_artifact::tests::": 10,
                "sumeragi::bodies::tests::": 15,
                "sumeragi::bodies::tests::original_body_read_can_be_pruned_and_reports_only_actual_missing_source": 1,
                "sumeragi::node::replay::check::crash_tests::": 5,
                "sumeragi::node::replay::check::tests::inventory_checks_the_locked_root_and_reads_nested_namesakes": 1,
                "snapshot::checkpoint_pending::tests::": 14,
                "snapshot::checkpoint_store::tests::": 5,
                "snapshot::native_snapshot_moves_keep_exact_artifacts_and_refuse_occupied_names": 1,
                "snapshot::tests::bound_generation_rejects_same_byte_directory_substitution": 1,
                "kura::checkpoint_prefix::tests::": 11,
                "kura::tests::sidecar_physical_": 4,
                "receiver_snapshot::fastpq_source_archive_tests::": 12,
                "receiver_snapshot::fastpq_source_archive_bridge_tests::": 11,
                "kura_native_directory_sync_": 2,
                "native_tree_snapshot_": 2,
                "kura::native_journal_tests::native_commit_marker_sync_preserves_create_and_replace_readback": 1,
                "kura::tests::native_generic_session_tests::": 2,
                "kura::tests::native_mutation_directory_barriers::": 4,
                "kura::tests::native_pipeline_public_callers::": 3,
                "query::provider_ingest_finalized::tests::": 96,
                "query::reputation_finalized::tests::": 68,
                "query::stream_token_gateway::tests::": 19,
                "query::stream_token_gateway::storage::tests::": 10,
                "query::stream_token_gateway::observation::tests::": 23,
                "gateway_storage_missing_or_rolled_back_heads_cannot_hide_retained_history": 1,
                "serving_consumption_rechecks_durable_qc_even_without_state_publication": 1,
                "pipeline_gas_policy::tests::policy_and_receiver_preserve_original_scoped_resource_refusals": 1,
                "full_reverse_opaque_tail_and_fixed_multisig_id_geometry_are_admitted": 1,
                "named_descriptor_and_fixed_owner_commitments_are_exact_local_work": 1,
                "asset_id_domain_commitment_policy_and_count_geometry_preserve_typed_refusal": 1,
                "complete_asset_account_domain_scope_geometry_preserves_refusal": 1,
                "complete_escrow_controller_id_status_and_optional_projection_geometry_is_paid": 1,
                "borrowed_account_geometry_prepays_one_commitment_per_operand": 1,
                "full_repo_name_and_account_geometry_precedes_equal_or_unequal_keys": 1,
                "state::tiered::geometry_attempt::tests::": 12,
                "state::tiered::geometry_attempt::tests::native_kura_sibling_pin_allows_cold_root_startup_relabel_and_rollback": 1,
                "state::tiered::geometry_attempt::tests::preparation_refuses_moving_a_configured_root_or_its_ancestor": 1,
                "native_finalized_archive_root_": 2,
                "kura::native_compaction_recovery_tests::": 1,
                "kura::lane_geometry::tests::native_geometry_snapshot_": 1,
                "kura::lane_geometry::tests::native_geometry_completed_reader_": 1,
                "kura::lane_geometry::tests::prepared_geometry_journal_": 10,
                "kura::lane_geometry::tests::raw_geometry_": 12,
                "kura::lane_geometry::tests::original_recovery_release_tests::": 8,
                "state::tests::geometry_completion_tests::": 8,
                "state::tests::configured_lane_catalog_": 6,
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
                "soracloud::tests::public_service_discovery_cross_binds_canonical_document_and_artifact_envelope",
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
                "taira_dataspace_deploy::definition::tests::native_state_root_is_private_original_and_status_never_creates_it": 1,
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
            "iroha_crypto",
            (
                "soranet::pow::tests::revocation_store_",
                "soranet::pow::tests::raw_ticket_revocation_",
                "soranet::replay::tests::",
                "soranet::replay_lock::tests::",
                "soranet::snapshot_file::",
                "soranet::token::tests::persistent_store_",
            ),
            minimum={
                "revocation_store_materializes_empty_ledger_on_load": 1,
                "revocation_store_high_watermark_prevents_clock_rollback_replay": 1,
                "revocation_store_rejects_concurrent_ledger_owner": 1,
                "raw_ticket_revocation_rejects_replay_and_persists": 1,
                "ledger_lock_reserves_its_live_sidecar_name": 1,
                "persistent_store_blocks_replay_after_restart": 1,
                "soranet::replay::tests::": 1,
                "soranet::snapshot_file::windows::tests::": 4,
            },
        ),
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
                "makoto_keyed_cut::makoto_reader_seed_is_private_and_never_replaced",
                "secure_file_metadata::tests::",
                "zk_attachments::tests::exact_",
                "native_artifact_publication_syncs_parent_and_preserves_exact_retry",
                "sorafs::gateway::compliance::",
                "sorafs::token::",
                "sorafs::stream_token_",
                "sorafs::api::stream_token_",
                "sorafs::api::advert_tests::storage_token_",
                "sorafs::api::advert_tests::car_route_",
                "sorafs::api::advert_tests::chunk_route_body_retains_concurrency_until_eof_or_cancellation",
                "sorafs::api::advert_tests::range_admission_cancellation_keeps_physical_permits_and_releases_discarded_result",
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
                "sorafs::token::tests::": 33,
                "sorafs::token::signer_finality_native_custody_tests::": 9,
                "cancelled_account_worker_recovers_one_exact_receipt_with_fresh_observations": 1,
                "sorafs::stream_token_runtime::tests::enabled_issuer_requires_operator_signatures": 1,
                "sorafs::stream_token_admission::tests::": 21,
                "callback_crash_retains_row_for_exact_restart_replay": 1,
                "sorafs::stream_token_cleanup::tests::": 11,
                "sorafs::api::stream_token_body::tests::": 7,
                "sorafs::api::stream_token_enforcement::lease_window_tests::": 2,
                "sorafs::api::stream_token_enforcement::attempt_tests::": 2,
                "sorafs::api::advert_tests::storage_token_": 14,
                "storage_token_runtime_signer_failures_are_payload_free_and_fail_closed": 1,
                "sorafs::api::advert_tests::car_route_": 7,
                "car_route_current_custody_cutoff_excludes_revoked_unavailable_stale_and_wrong_phase": 1,
                "strict_startup_retains_original_signers_and_exclusive_store_custody": 1,
                "strict_startup_rejects_invalid_durable_store_root": 1,
                "persisted_record_reader_enforces_the_open_file_byte_limit": 1,
            },
        ),
        Suite(
            "irohad_lib",
            (
                "compatibility_probe::tests::",
                "replay_check::tests::",
                "soracloud_runtime::tests::windows_inrou_egress_",
                "soracloud_runtime::tests::read_json_optional_treats_only_a_missing_file_as_absent",
                "soracloud_runtime::tests::startup_discards_what_an_earlier_process_published",
                "input_close::tests::",
                "soracloud_runtime::inrou_cgroup_io_device_tests::tests::cgroup_io_device_",
                "soracloud_runtime::tests::inrou_runtime_log_drain_caps_output_and_marks_truncation",
                "runtime_credential::tests::",
                "signer_operation::journal::inventory_pool::tests::",
                "signer_operation::journal::portable_tests::",
                "signer_operation::stream_token::native::tests::",
                "sorafs_stream_token_gateway_runtime::",
                "sorafs_provider_ingest_finalized_query::current_source_assignment::stream_token_custody_tests::",
                "sorafs_repair_source::tests::",
                "sorafs_native_software_signers::tests::",
                "sorafs_provider_ingest_runtime::native_software::tests::",
            ),
            minimum={
                "compatibility_probe::tests::": 9,
                "replay_check::tests::": 12,
                "soracloud_runtime::tests::windows_inrou_egress_": 4,
                "read_json_optional_treats_only_a_missing_file_as_absent": 1,
                "startup_discards_what_an_earlier_process_published": 1,
                "inventory_keeps_empty_locked_files_and_complete_nonempty_bytes": 1,
                "check_storage_refuses_a_store_owned_by_a_running_node": 1,
                "check_replay_refuses_a_store_owned_by_a_running_node": 1,
                "input_close::tests::": 5,
                "soracloud_runtime::inrou_cgroup_io_device_tests::tests::cgroup_io_device_": 4,
                "actual_child_stdin_data_and_original_pipe_close_drive_shutdown": 1,
                "runtime_credential::tests::": 6,
                "runtime_credential::tests::credential_fixtures_keep_independent_private_stores": 1,
                "runtime_credential_requires_an_absolute_single_link_file": 1,
                "windows_runtime_credential_rejects_inherited_access_and_competing_writers": 1,
                "signer_operation::journal::inventory_pool::tests::": 6,
                "signer_operation::journal::portable_tests::": 9,
                "native_lock_control_substitution_never_becomes_missing_receipt_authority": 1,
                "native_pinned_receipt_excludes_a_separate_process_until_its_last_owner_drops": 1,
                "signer_operation::stream_token::native::tests::": 32,
                "native_software_issue_and_recovery_execute_exact_signed_queue_operations": 1,
                "native_production_issuer_releases_verifiable_cid_token_and_rechecks_revocation": 1,
                "sorafs_stream_token_gateway_runtime::tests::": 5,
                "sorafs_stream_token_gateway_runtime::native::tests::": 15,
                "native_gateway_recorder_custody_rejects_missing_unsafe_and_substituted_credentials": 1,
                "native_gateway_provider_executes_real_admission_ack_serving_and_release_under_one_deadline": 1,
                "native_background_recovers_external_pending_and_keeps_startup_checks_signed": 1,
                "stream_token_custody_tests::source_stream_token_control_": 2,
                "sorafs_repair_source::tests::native_repair_": 2,
                "windows_native_signer_refuses_inherited_dacl_and_competing_writer": 1,
                "windows_native_signer_refuses_symlink_to_valid_credential": 1,
                "native_checkpoint_windows_ownership_denies_write_delete_and_reopen_can_recover": 1,
            },
            allowed_ignores=(
                "input_close::tests::stdin_shutdown_child_fixture",
                "signer_operation::journal::portable_tests::receipt_lease_child",
            ),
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
                "discovery_hint_rejects_a_second_name_for_valid_bytes": 1,
                "discovery_hint_rejects_a_symlink_to_the_original_operation": 1,
                "root_accepts_relative_and_existing_dot_paths_without_creating_missing_parents": 1,
            },
            allowed_ignores=("journal::tests::relative_root_child",),
        ),
        Suite("iroha_sccp_rpc", ("endpoints::tests::",), minimum={"native_secret_header_": 3}),
    ),
    "sdk": (
        *sdk_suites(windows=True),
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
            "sorafs_car",
            target=("--test", "sorafs_fetch_cli"),
            features="cli",
            minimum={
                "fetch_cli_": 10,
                "release_help_writes_usage_to_stdout_and_rejects_invalid_arguments": 1,
            },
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
            allowed_ignores=(
                "routing_authority::tests::measure_index_and_lookup_cost",
                "soranet::tests::private_fetch::largest_private_read_at_production_cost",
                "soranet::tests::selection_benchmark::benchmark_route_selection",
            ),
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
                "release_help_writes_usage_to_stdout_and_rejects_invalid_arguments": 1,
                "proof_stream_rejects_retired_root_and_verification_budget_flags": 1,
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
                "windows_root_walk_allows_unrelated_sibling_changes": 1,
                "windows_root_walk_rejects_indirect_parent_of_the_same_directory": 1,
                "retained_directory_retries_only_transient_metadata_races_on_the_same_handle": 1,
                "two_slot_open_create_is_concurrent_and_canonical_wins": 1,
                "source_loader_accepts_checkpointed_full_history_from_real_publisher": 1,
                "slow_fetch_renews_the_source_lease_until_atomic_storage_finishes": 1,
                "missed_renewal_expires_the_claim_before_fetch_can_finish": 1,
                "mutating_storage_soft_timeout_awaits_late_success_without_retry": 1,
                "cooperative_shutdown_drains_an_active_store_and_admits_no_further_row": 1,
                "governance_rooted_fs::windows_two_slot_tests::": 6,
                "checkpoint_cache_windows_": 3,
                "windows_open_retains_the_reparse_entry_instead_of_its_target": 1,
                "rooted_file_open_rejects_reparse_point": 1,
                "checkpoint_writer_reopens_and_preserves_custody_across_processes": 1,
                "publication_signed_head_restart_and_tamper_lane": 1,
                "block_prefix_archive_store_": 2,
                "pruned_prefix_archives_resume_and_fail_closed_across_restarts": 1,
            },
            allowed_ignores=(
                "durable_transaction_forwarder::tests::checkpoint_writer_process_probe",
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
    # Pretty libtest decorates expected panics, including Torii's operator
    # signature check. The decoration is not part of the Rust test name.
    separator = r"(?: - should panic)? \.\.\. "
    cases = re.findall(
        rf"^test (\S+){separator}(.*?)(?=^test (?:\S+{separator}|result: )|\Z)", output, re.M | re.S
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
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--group", choices=GROUPS, action="append", help="repeat to combine groups, defaults to all")
    selection.add_argument("--check-host", action="store_true", help="check tools, link privileges and checkout without building")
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
    try:
        if not args.group or set(args.group).intersection({"core", "cli", "services", "sccp", "sorafs"}):
            check_link_creation()
        if not args.group:
            check_checkout_link(ROOT)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    if args.check_host:
        print(f"{HOST} tools, file and directory symlinks and tracked Swift link verified")
        return 0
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
        "IROHA_PORTABLE_SIGNER_JOURNAL_LEASE_CHILD_PATH",
        "IROHA_SCCP_RELATIVE_ROOT_CHILD",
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
