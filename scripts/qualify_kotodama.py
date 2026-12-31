#!/usr/bin/env python3
"""Run the paid Kotodama, production Core and real-validator acceptance cases.

Requires Python 3.11+, the repository Rust and Lean toolchains and local networking.
Keep the evidence directory and both target directories outside the source tree.
Tests run against binaries built with the native bundle’s deploy profile. This gate covers the named
scenarios only. It does not attest signing, packaging or hardware parity.
"""
from __future__ import annotations

import argparse
import binascii
from concurrent.futures import ThreadPoolExecutor, as_completed
from decimal import Decimal
from fractions import Fraction
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
BIN_ARGS = ("build --locked --profile deploy -p irohad -p iroha_kagami -p kotodama_toolchain "
            "--bin iroha3d --bin kagami --bin koto")
TEST_ARGS = ("test --locked --no-fail-fast -p iroha_core -p integration_tests "
             "-p kotodama_lang -p kotodama_toolchain -p ivm -p ivm_abi --test cli_smoke "
             "--features iroha_core/iroha-core-tests,iroha_core/dev-tools --lib --bin koto "
             "--test ivm_group_01 --test ivm_group_02 --test ivm_group_03 --test ivm_group_04 "
             "--test ivm_group_06 --test ivm_group_07 --test ivm_group_08 --test ivm_group_09 "
             "--test iroha_core_group_03 --test core_api --test sumeragi --no-run")
DELAYED = "threshold_escrow::settlement::replay::delayed::verified_tick_reaches_delayed_observer"
TRANSPORT_HOLD = "observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality"
COUNTER = "contracts::dynamic_and_helper_hidden_contract_writes_serialize_on_four_peers"
# Keep the module filter broad enough to run new probes. Libtest filters match
# substrings, so verify the required full paths independently of discovery.
SETTLEMENT_TESTS = frozenset(
    "state::output_capacity::producer::tests::network::contract_events::kotodama_settlement::" + case
    for case in (
        "paid_contract_credits_the_receiver_then_burns_only_the_actual_fee",
        "direct_contract_payment_owes_no_instruction_only_fee",
        "failed_second_transfer_rolls_back_principal_but_retains_the_burn",
        "out_of_gas_burn_includes_first_use_controller_outside_the_vm_cap",
        "sponsored_execution_debits_exact_custody_vault_and_three_windows",
        "stale_sponsor_revision_cannot_debit_the_signer_as_fallback",
        "charged_exhaustion_leaves_only_the_actual_fee_unavailable_for_retry",
        "rejected_transfer_batch_and_retry_burn_twice_but_pay_once",
    )
) | frozenset({
    "executor::kotodama_settlement::tests::missing_success_receipt_is_allowed_only_when_direct_rates_are_zero",
})
ORACLE_GAS_TESTS = frozenset(
    "smartcontracts::ivm::host::tests::oracle_gas_tests::" + case for case in (
        "oracle_batch_preflights_the_aggregate_price_before_queueing",
        "oracle_bounded_quotes_match_core_preparation",
        "oracle_lock_open_charges_the_instruction_and_the_full_custody_tlv",
        "oracle_mixed_queue_matches_lean_at_both_funding_boundaries",
        "oracle_native_reservations_cover_metered_queues_and_refund_the_difference",
        "oracle_ordered_queue_matches_the_lean_threshold_and_net_charge",
        "oracle_reserve_minimum_agrees_with_production_preparation",
        "oracle_subscription_and_batch_match_lean_at_funding_boundaries",
        "oracle_sysvar_payload_uses_the_schedule_and_saturates",
    )
)
ORACLE_PROFILE_TESTS = frozenset({
    "executor::oracle_profile_admission_tests::aggregation_tracks_the_current_root_and_never_runs_at_genesis",
    "runtime::catalog::oracle_profile::tests::oracle_host_is_reviewable_but_neither_advertised_nor_selectable",
    "smartcontracts::ivm::profile::tests::oracle_candidate_is_distinct_and_unavailable_for_execution",
    "smartcontracts::ivm::host::oracle_reading::tests::oracle_clocks_follow_the_execution_class_on_a_shared_host",
    "smartcontracts::ivm::host::oracle_reading::tests::oracle_registry_and_native_instruction_prices_agree",
    "smartcontracts::ivm::host::oracle_reading::tests::oracle_view_requires_a_header_and_generic_host_stays_closed",
    "smartcontracts::ivm::host::oracle_reading::tests::reading_follows_registration_history_and_active_version",
    "smartcontracts::ivm::host::oracle_reading::tests::reading_is_refused_without_state_or_with_a_future_event",
    "smartcontracts::ivm::host::tests::authenticated_test_probe_completes_unit_and_preserves_syscall_observation",
    "smartcontracts::ivm::host::tests::authenticated_test_probe_setup_gas_matches_real_root_and_staging_work",
})
IVM_PROVED_REFUSAL = "contracts::ivm_proved::four_validator_ivm_proved_rejects_unavailable_execution_and_preserves_state"
CONTRACT_TESTS = (
    "contracts::contract_v1_executes_and_survives_four_peer_native_finality_restart",
    "contracts::contract_v1_genesis_registered_artifact_executes_and_survives_four_peer_native_finality_restart",
    "contracts::contract_owner_lifecycle_cas_and_transfer_converge_on_four_peers",
    COUNTER,
    "contracts::typed_core_query_pagination_is_deterministic_on_four_peers",
    IVM_PROVED_REFUSAL,
)
KOTO_VERIFY_TESTS = (
    "verify::tests::lean_report_checks_directory_and_filename_aliases_on_the_output_volume",
    "verify::tests::lean_report_cannot_replace_an_export",
    "verify::tests::gas_bound_gates_verification_and_publication_on_the_same_image",
    "verify::tests::gas_limits_distinguish_normal_return_from_traps_in_verify_and_build",
    "verify::tests::lean_exports_only_certified_goals_of_partial_reports",
    "verify::tests::lean_names_are_unique_after_sanitization_and_case_folding",
    "verify::tests::lean_requires_a_term_for_every_proved_goal",
    "verify::tests::lean_source_and_bytecode_with_the_same_stem_both_survive",
)
SCENARIOS = {
    "ivm_abi": ("syscalls::axt_pair::tests::",),
    "cli_smoke": ("koto_build_named_axt_pair_profile_smoke",),
    "ivm": (
        "ivm::call_runtime::tests::axt_pair_reuses_only_the_fresh_single_blob_at_root_entry",
        "ivm::tests::axt_pair_has_one_public_input_and_no_private_host_fallback",
        "proof_coverage::tests::anchored_pair_is_inventoried_only_for_its_governed_profile",
        "schedule_hash_binds_", "oracle_schedule_", "state_scan::tests::",
        "state_map_key_at_", "state_map_path_", "value_record::capture::tests::",
        "value_record::materialize_tests::", "argument_record::tests::",
        "value_utilities::tests::",
        "host::tests::execution_summary_and_merkle_quotes_match_actual_costs",
    ),
    "ivm_group_01": ("abi_hash_table::", "abi_hash_versions::", "abi_policy::",
                     "abi_syscall_list_golden::"),
    "ivm_group_03": ("gas_schedule_hash::", "host_syscall_coverage::"),
    "ivm_group_04": ("kotodama_call_facts::",),
    "ivm_group_06": ("pointer_type_ids_golden::",
                     "numeric_syscalls::every_shipping_numeric_syscall_executes_with_a_semantic_assertion"),
    "kotodama_lang": (
        "compiler::tests::governed_axt_pair_stages_owned_argument_once_only_on_the_selected_profile",
        "verify::tests::typed_verification_cannot_claim_a_requested_bytecode_check_without_an_image",
        "verify::tests::strict_coverage_requires_a_contract_for_every_public_entry",
        "compiler::tests::target_profile_follows_the_host_policy",
        "pointer_literals::tests::",
        "verify::tests::progress::", "verify::tests::ledger::",
        "compiler::call_facts::tests::",
        "compiler::tests::declaration_order_does_not_change_the_code_of_a_shared_chain",
        "compiler::tests::an_authority_hint_does_not_outlive_the_caller_that_justified_it",
    ),
    "kotodama_toolchain": (
        "koto_test_driver::tests::a_literal_argument_in_one_file_does_not_replace_a_value_passed_in_another",
    ),
    "koto": ("gas::", *KOTO_VERIFY_TESTS),
    "iroha_core": (
        "runtime::attestation::tests::the_release_advertises_dormant_profiles_while_each_root_requires_its_selection",
        "runtime::catalog::axt_pair::tests::axt_pair_requires_governed_receipts_and_its_own_active_profile",
        "smartcontracts::ivm::host::instruction_bridge::tests::only_the_lifecycle_host_grants_obligation_operations",
        "smartcontracts::ivm::profile::tests::interfaces_resolve_one_abi_v1_profile",
        "state::axt_source_transfer::ordinary::tests::axt_governed_",
        "oracle_gas_tests::", *sorted(ORACLE_PROFILE_TESTS), "executor::kotodama_settlement::tests::",
        "zk_vote_tally_syscall_", "from_state_hydrates_zk_snapshots", "zk_roots_prepare_reserves_gas_",
        "smartcontracts::ivm::host::pointer_abi_tests::authorized_view_binding_rejects_effect_syscalls_before_input_decode",
        "fixed_context_preflight_matches_canonical_publication",
        "native_event_", "smartcontracts::ivm::host::output_measurement_tests::",
        "subscription_json_distinguishes_document_limit_from_local_refusal",
        "subscription_json_failure_discards_only_the_staged_queue",
        "local_refusal_subscription_usage_arguments_defer",
        "local_refusal_subscription_metadata_readings_defer",
        "subscription_bill_fixed_plan_transfers_and_reschedules",
        "subscription_bill_short_reserve_rolls_back_all_five_priced_instructions",
        "subscription_usage_recording_and_billing_use_nominal_quantities",
        "subscription_plan_metadata_rejects_negative_usage_unit_price",
        "subscription_bill_failed_reschedules_and_records_invoice",
        "subscription_bill_suspends_after_max_failures",
        "setup_snapshot_tests::create_nfts_recipient_prefix_reproduces_the_complete_account_snapshot",
        "pointer_abi_tests::axt_stage_anchored_spend_preserves_exact_signed_wire_in_call_order",
        "pointer_abi_tests::axt_touch_rejects_manifest_prefix_violation_with_context",
        "resolve_account_alias_syscall_",
        "oracle_native_reservations_cover_metered_queues_and_refund_the_difference",
        "get_account_balance_syscall_",
        "oracle_balance_query_matches_the_measured_budget_and_refund",
        "network::contract_events::kotodama_settlement::",
        "network::contract_events::actual_", "network::nexus_receipts::", "network::fees::",
        "executor::root_fees::tests::", "dispatched_call_contract_", "call_contract_syscall_rolls_back_",
        "typed_contract_call_", "nested_call_gas_tests::",
        "nested_view_rollback_preserves_reads_but_discards_writes",
        "nested_call_funding_refuses_without_effects_then_retries",
    ),
    "iroha_core_group_03": ("kotodama_", "ivm_corehost_", "ivm_manifest_abi_reject::",
                            "ivm_syscall_policy::", "ivm_pointer_abi_"),
    "core_api": (
        "threshold_escrow::settlement::", "threshold_escrow::threshold_escrow_",
        *CONTRACT_TESTS,
    ),
    "sumeragi": ("four_validators_commit_a_transaction", "validators_restart_one_and_all",
                 "a_crashed_leader_is_replaced") + ((TRANSPORT_HOLD,) if os.name == "posix" else ()),
}
GAS_LIMIT = 10_000_000
# Cross-check the default non-ZK C10 profile against the reviewed ABI, the
# schedule golden and CompilerSession::policy_fingerprint (production, SORA).
# The integration harness independently emits the values it compiled with.
ABI_V1 = "53704f53d8ca5eef21077f3f678b89dcd3d248a7ad25eb5e33514743dcd72ca5"
SCHEDULE = "46aa31d828ba8b2dbc61017555b36817398bcaed9f417a54b555b927cce6e4cf"
POLICY = "5ce95ee3e65c7f34bef0efe427584b749d5a27b38a9525ffe9133c96deaf354b"
TRANSFER_GAS = 180
CODEC_BASE = 32
MAX_ARGUMENT_RECORD_GAS = 3_465_034
VALUE_UTILITY_BASE = 32
MAX_RETURN_RECORD_BYTES = 1_048_537
# Independent reviewed values, in ivm::gas::prepared::inputs order.
# Verify those values before deriving a digest from the expected schedule.
PREPARED_INPUTS = {
    "native_transfer_gas": TRANSFER_GAS,
    "state_value_codec_base": CODEC_BASE,
    "max_argument_record_gas": MAX_ARGUMENT_RECORD_GAS,
    "value_utility_base": VALUE_UTILITY_BASE,
    "max_return_record_bytes": MAX_RETURN_RECORD_BYTES,
    "heap_start": 1_048_576,
    "heap_max_size": 1_048_576,
    "heap_size": 1_048_576,
    "argument_decode_base": 32,
    "argument_decode_per_byte": 1,
    "tlv_envelope_bytes": 39,
    "max_argument_record_bytes": 1_048_576,
    "max_argument_schema_bytes": 65_536,
    "max_argument_nodes": 256,
    "max_argument_words": 8_192,
    "max_return_words": 8_192,
    "max_entrypoint_list_capacity": 64,
    "max_state_value_nodes": 256,
    "max_state_value_words": 256,
    "max_state_value_schema_bytes": 65_536,
    "max_state_value_record_bytes": 1_048_576,
    "max_state_list_capacity": 64,
    "list_header_words": 2,
    "list_word_bytes": 8,
    "sum_header_words": 1,
    "sum_word_bytes": 8,
    "state_scan_candidates": 64,
    "state_scan_instance_bytes": 1_024,
    "state_scan_schema_bytes": 83_072,
    "state_cursor_bytes": 65_536,
    "max_returned_scan_gas": 2_328_839,
    "max_int_frame_bytes": 108,
    "max_decimal_frame_bytes": 109,
    "max_quantity_frame_bytes": 109,
    "numeric_envelope_overhead": 39,
    "vrf_seed_absent": 24,
    "vrf_seed_present": 56,
    "native_custom_gas": 128,
    "native_register_gas": 200,
    "native_record_read_escrow": 32_768,
    "max_nft_recipients": 256,
    "max_abort_payload_bytes": 65_536,
    "max_merkle_levels": 64,
    "json_result_slack": 16,
    "native_input_slots": 6,
    "numeric_frame_header_bytes": 40,
    "native_unregister_gas": 150,
    "native_set_kv_gas": 64,
    "native_per_byte_json": 1,
    "trigger_registration_surcharge": 50,
    "max_json_bytes": 1_048_576,
}
PAID = "threshold_escrow::settlement::paid_progress_and_escrow_settle_on_four_validators"
# A prefix can still match after one of its obligations disappears. Bind the
# ABI, compiler, pricing, verification and network regressions by name.
REQUIRED_TESTS = {
    "ivm_abi": {
        "syscalls::axt_pair::tests::pair_header_alone_cannot_claim_contract_identity",
        "syscalls::axt_pair::tests::pair_has_one_new_contract_only_operation",
    },
    "cli_smoke": set(SCENARIOS["cli_smoke"]),
    "ivm": {
        "ivm::call_runtime::tests::axt_pair_reuses_only_the_fresh_single_blob_at_root_entry",
        "ivm::tests::axt_pair_has_one_public_input_and_no_private_host_fallback",
        "proof_coverage::tests::anchored_pair_is_inventoried_only_for_its_governed_profile",
        "gas::tests::schedule_hash_binds_the_pair_root_charge_and_byte_linear_call",
        "gas::tests::schedule_hash_binds_domain_version_opcode_order_and_costs",
        "gas::tests::schedule_hash_binds_every_named_host_formula_parameter_and_order",
        "gas::tests::schedule_hash_binds_the_complete_live_ledger_query_formula",
        "gas::tests::schedule_hash_binds_the_complete_live_vrf_formula",
        "gas::tests::schedule_hash_binds_vrf_syscalls_to_the_vrf_formula_family",
        "gas::tests::schedule_hash_binds_every_ledger_query_syscall_to_its_formula_family",
        "gas::tests::schedule_hash_binds_every_staged_metering_phase_name_tag_and_order",
        "gas::tests::schedule_hash_binds_exhaustive_syscall_metering_records",
        "gas::prepared::tests::schedule_hash_binds_every_prepared_input_and_its_name",
        "gas::tests::oracle_schedule_binds_prepared_and_measured_inputs",
        "gas::tests::oracle_schedule_binds_each_extra_price_and_limit",
        "gas::tests::oracle_schedule_binds_all_native_rates_and_quote_fields",
        "gas::tests::oracle_schedule_rejects_registry_without_native_prices",
        "core_host::tests::oracle_schedule_json_reservation_and_debit_include_the_prepared_option_size",
        "value_utilities::tests::oracle_schedule_utility_bounds_match_the_prepared_inputs",
        "host::tests::oracle_schedule_abort_quote_enforces_the_prepared_descriptor_cap",
        "host::tests::execution_summary_and_merkle_quotes_match_actual_costs",
        "value_record::materialize_tests::funded_arguments_install_once_without_public_input_transport_or_record_decode",
        "value_record::materialize_tests::funded_return_transfer_uses_explicit_escrow_and_preserves_call_descriptors",
        "value_record::materialize_tests::empty_captured_root_is_metered_and_selection_invalidates_preparation",
        "value_record::materialize_tests::funded_return_copy_retries_original_record_after_pool_shrink_and_guest_capacity_failure",
    },
    "ivm_group_03": {
        "host_syscall_coverage::abi_v1_allowed_syscalls_are_covered_by_lightweight_hosts",
        "host_syscall_coverage::abi_v1_allowed_syscalls_have_one_exhaustive_host_metering_registry",
        "host_syscall_coverage::abi_v1_prepare_paths_never_treat_an_allowed_syscall_as_unclassified",
        "host_syscall_coverage::fastpq_batch_scope_syscalls_charge_fixed_gas_in_all_hosts",
        "host_syscall_coverage::ledger_query_syscalls_use_the_descriptor_bound_v1_formula",
        "host_syscall_coverage::normalize_norito_bytes_is_identical_across_lightweight_hosts",
        "host_syscall_coverage::state_get_metering_reserves_available_gas_and_retains_its_exact_formula",
        "gas_schedule_hash::candidate_metering_cannot_replace_a_live_schedule",
        "gas_schedule_hash::candidate_classifies_the_read_and_every_changed_quote",
        "gas_schedule_hash::schedule_hash_matches_expected_digest",
        "gas_schedule_hash::schedule_opcode_set_has_no_duplicates",
    },
    "ivm_group_01": {
        "abi_hash_table::abi_hash_markdown_matches_computed_values",
        "abi_syscall_list_golden::axt_pair_adds_only_the_governed_contract_syscall",
        "abi_hash_versions::axt_pair_has_a_distinct_governed_abi",
        "abi_hash_versions::abi_hash_has_valid_iroha_hash_marker",
        "abi_hash_versions::abi_hash_is_stable",
        "abi_hash_versions::abi_hash_matches_v1_golden",
        "abi_hash_versions::abi_v1_account_recovery_propose_takes_a_norito_controller",
        "abi_hash_versions::abi_v1_execute_instruction_binds_typed_x509_queue_semantics",
        "abi_hash_versions::abi_v1_register_asset_requires_owning_domain",
        "abi_hash_versions::named_runtime_lifecycle_profile_has_exact_separate_identity_without_changing_v1",
        "abi_policy::first_release_compiler_runtime_syscalls_are_ungated_in_abi_v1",
        "abi_policy::pointer_type_policy_allows_soracloud_response_under_abi_v1",
        "abi_policy::syscall_policy_allows_known_and_rejects_unknown_for_v1",
        "abi_syscall_list_golden::abi_syscall_list_matches_golden",
        "abi_syscall_list_golden::named_runtime_lifecycle_profile_keeps_the_exact_v1_syscall_numbers",
    },
    "ivm_group_04": {
        "kotodama_call_facts::a_diamond_uses_the_argument_of_each_caller",
        "kotodama_call_facts::a_function_reached_directly_and_through_another_keeps_both_arguments",
        "kotodama_call_facts::a_literal_caller_cannot_make_a_recursive_chain_compilable",
        "kotodama_call_facts::a_longer_chain_uses_the_argument_of_each_caller",
        "kotodama_call_facts::a_private_list_argument_aliases_only_the_handle_selected_at_runtime",
        "kotodama_call_facts::a_two_function_chain_uses_the_argument_of_each_caller",
        "kotodama_call_facts::an_account_check_sees_the_caller_and_not_a_literal_from_elsewhere",
        "kotodama_call_facts::branch_and_loop_joins_preserve_each_word_of_a_private_call",
        "kotodama_call_facts::random_call_graphs_compute_the_source_result",
    },
    "ivm_group_06": {
        "numeric_syscalls::every_shipping_numeric_syscall_executes_with_a_semantic_assertion",
        "pointer_type_ids_golden::named_runtime_lifecycle_profile_preserves_every_pointer_id_and_policy",
        "pointer_type_ids_golden::numeric_pointer_ids_are_exactly_the_v1_reset_layout",
        "pointer_type_ids_golden::pointer_policy_allows_expected_types_for_v1",
        "pointer_type_ids_golden::pointer_type_ids_match_golden",
        "pointer_type_ids_golden::unassigned_numeric_pointer_id_is_unknown_and_never_allowed",
    },
    "kotodama_lang": {
        "compiler::tests::governed_axt_pair_stages_owned_argument_once_only_on_the_selected_profile",
        "verify::tests::typed_verification_cannot_claim_a_requested_bytecode_check_without_an_image",
        "verify::tests::strict_coverage_requires_a_contract_for_every_public_entry",
        "compiler::tests::target_profile_follows_the_host_policy",
        "pointer_literals::tests::pointer_constructors_reject_external_runtime_parameters_during_check",
        "pointer_literals::tests::axt_runtime_spend_bytes_decode_the_exact_pointer_type_before_staging",
        "pointer_literals::tests::axt_runtime_spend_bytes_do_not_admit_other_types_or_constructors",
        "pointer_literals::tests::pointer_constructors_preserve_literals_specialization_and_typed_parameters",
        "pointer_literals::tests::encoded_pointer_bytes_preserve_the_carrier_contract",
        "pointer_literals::tests::axt_pointer_literals_check_and_build_reject_invalid_payloads_identically",
        "pointer_literals::tests::axt_pointer_literals_preserve_valid_bindings_and_specialized_calls",
        "compiler::call_facts::tests::a_call_that_omits_an_argument_proves_nothing_about_it",
        "compiler::call_facts::tests::a_fact_that_a_later_caller_refutes_leaves_nothing_behind",
        "compiler::call_facts::tests::facts_that_every_caller_shares_reach_the_end_of_a_chain",
        "compiler::call_facts::tests::outside_callers_cycles_and_redefinitions_get_no_facts",
        "compiler::call_facts::tests::random_call_graphs_match_the_values_that_can_reach_each_parameter",
        "compiler::tests::an_authority_hint_does_not_outlive_the_caller_that_justified_it",
        "compiler::tests::declaration_order_does_not_change_the_code_of_a_shared_chain",
        "verify::tests::ledger::executable_balance_reads_share_a_snapshot_independent_of_projected_payments",
        "verify::tests::ledger::mint_and_burn_affect_one_ambient_partition",
        "verify::tests::ledger::named_transfer_debits_the_source_but_does_not_fix_destination_routing",
        "verify::tests::ledger::only_an_available_registration_supplies_the_transfer_scope",
        "verify::tests::ledger::only_fresh_ledgers_have_nonnegative_partition_balances",
        "verify::tests::ledger::payer_proves_the_commit_and_rollback_effects_without_promising_a_scope",
        "verify::tests::ledger::payment_claims_detect_changes_to_authority_amount_asset_direction_and_rollback",
        "verify::tests::progress::progress_accepts_integer_expressions_and_rechecks_retained_state",
        "verify::tests::progress::progress_cannot_assume_a_queued_zero_mint_will_settle",
        "verify::tests::progress::progress_is_erased_and_certified_alongside_actual_bytecode",
        "verify::tests::progress::progress_rejects_blocked_last_step_stalls_resets_and_negative_ranks",
        "verify::tests::progress::progress_rejects_outer_rollback_or_guard_in_an_unfolded_helper",
        "verify::tests::progress::progress_requires_a_verified_public_driver_and_an_integer_state_rank",
    },
    "kotodama_toolchain": set(SCENARIOS["kotodama_toolchain"]),
    "koto": {
        "gas::tests::codec_and_fixed_quotes_cover_complete_input_and_response_work",
        *KOTO_VERIFY_TESTS,
        "gas::counted::tests::transfer_and_break_preserve_the_saved_index_and_common_exit",
        "gas::execution_tests::gas_bound_covers_numeric_calls_sums_and_counted_loops",
        "gas::page::tests::integer_reduction_uses_fresh_bytes_instead_of_the_guest_count",
        "gas::execution_tests::fixed_context_replies_bound_the_preflight_and_the_return",
        "gas::execution_tests::prepared_inputs_name_each_subscription_charge",
        "gas::tests::returned_core_quotes_keep_peak_unknown_and_charge_each_scall",
        "gas::execution_tests::subscription_documents_and_optional_effects_are_bounded_only_on_return",
        "gas::execution_tests::counted_loop_in_a_private_call_prices_both_join_paths",
        "gas::tests::private_calls_price_each_return_and_refuse_recursion_or_overflow",
    },
    "core_api": {
        *CONTRACT_TESTS, PAID,
        *((DELAYED,) if os.name == "posix" else ()),
        "threshold_escrow::threshold_escrow_refunds_when_unresolved",
        "threshold_escrow::threshold_escrow_releases_when_fully_funded",
        "threshold_escrow::settlement::deployed_driver_uses_the_image_checked_for_progress",
        "threshold_escrow::settlement::replay::retained_state::retained_replay_requires_genesis_complete_success_and_exact_state_height",
    },
    "iroha_core": SETTLEMENT_TESTS | ORACLE_GAS_TESTS | ORACLE_PROFILE_TESTS | {
        "runtime::attestation::tests::the_release_advertises_dormant_profiles_while_each_root_requires_its_selection",
        "runtime::catalog::axt_pair::tests::axt_pair_requires_governed_receipts_and_its_own_active_profile",
        "smartcontracts::ivm::host::instruction_bridge::tests::only_the_lifecycle_host_grants_obligation_operations",
        "smartcontracts::ivm::profile::tests::interfaces_resolve_one_abi_v1_profile",
        "state::axt_source_transfer::ordinary::tests::axt_governed_signed_pair_redeems_atomically_once_after_restart",
        "state::axt_source_transfer::ordinary::tests::axt_governed_contract_rejects_unverified_claim",
        "state::axt_source_transfer::ordinary::tests::axt_governed_signed_contract_redeems_once_after_restart",
        "smartcontracts::ivm::host::pointer_abi_tests::authorized_view_binding_rejects_effect_syscalls_before_input_decode",
        "smartcontracts::ivm::host::pointer_abi_tests::axt_stage_anchored_spend_preserves_exact_signed_wire_in_call_order",
        "smartcontracts::ivm::host::pointer_abi_tests::axt_touch_rejects_manifest_prefix_violation_with_context",
        "smartcontracts::ivm::host::setup_snapshot_tests::create_nfts_recipient_prefix_reproduces_the_complete_account_snapshot",
        "smartcontracts::ivm::host::tests::fixed_context_preflight_matches_canonical_publication",
        "smartcontracts::ivm::host::tests::from_state_hydrates_zk_snapshots",
        "smartcontracts::ivm::host::tests::local_refusal_subscription_metadata_readings_defer",
        "smartcontracts::ivm::host::tests::local_refusal_subscription_usage_arguments_defer",
        "smartcontracts::ivm::host::tests::native_event_preparation_does_not_traverse_guest_values_before_gas_reservation",
        "smartcontracts::ivm::host::tests::nested_call_funding_refuses_without_effects_then_retries",
        "smartcontracts::ivm::host::tests::nested_view_rollback_preserves_reads_but_discards_writes",
        "smartcontracts::ivm::host::tests::oracle_balance_query_matches_the_measured_budget_and_refund",
        "smartcontracts::ivm::host::tests::subscription_bill_failed_reschedules_and_records_invoice",
        "smartcontracts::ivm::host::tests::subscription_bill_fixed_plan_transfers_and_reschedules",
        "smartcontracts::ivm::host::tests::subscription_bill_short_reserve_rolls_back_all_five_priced_instructions",
        "smartcontracts::ivm::host::tests::subscription_bill_suspends_after_max_failures",
        "smartcontracts::ivm::host::tests::subscription_json_distinguishes_document_limit_from_local_refusal",
        "smartcontracts::ivm::host::tests::subscription_json_failure_discards_only_the_staged_queue",
        "smartcontracts::ivm::host::tests::subscription_plan_metadata_rejects_negative_usage_unit_price",
        "smartcontracts::ivm::host::tests::subscription_usage_recording_and_billing_use_nominal_quantities",
    },
    "sumeragi": set(SCENARIOS["sumeragi"]),
}
# Behavioral checks for host dispatch, returned values, metering and refusal.
# Includes direct Core probes, VM execution and separately scoped helper tests.
HOST_BEHAVIOR_TESTS = {
    "iroha_core": (
        "smartcontracts::ivm::host::fi_link_revision::tests::fi_revision_host_returns_exact_full_u64_tlv_and_shared_source_output_gas",
        "smartcontracts::ivm::host::generic_carrier::tests::declared_storage_uses_one_ordered_queue_and_exact_read_own_writes",
        "smartcontracts::ivm::host::oracle_reading::tests::oracle_clocks_follow_the_execution_class_on_a_shared_host",
        "smartcontracts::ivm::host::same_uid::tests::same_uid_host_returns_only_canonical_boolean_with_source_gas_and_no_allocations",
        "smartcontracts::ivm::host::tests::block_height_sysvar_uses_attached_transaction_context",
        "smartcontracts::ivm::host::tests::core_host_rejects_raw_private_witness_transport_without_mutation",
        "smartcontracts::ivm::host::tests::core_queries_return_typed_handles_and_specialists_remain_norito",
        "smartcontracts::ivm::host::tests::core_query_page_is_bounded_ordered_and_validates_arguments",
        "smartcontracts::ivm::host::output_measurement_tests::actual_counting_sink_overflow_remains_a_deterministic_limit_violation",
        "smartcontracts::ivm::host::output_measurement_tests::allocator_and_malformed_encoders_cannot_claim_a_byte_overflow",
        "smartcontracts::ivm::host::output_measurement_tests::deterministic_output_fault_keeps_diagnostic_drains_but_never_certified_artifacts",
        "smartcontracts::ivm::host::output_measurement_tests::encoder_unwind_cannot_export_prior_effects_or_a_partial_measurement",
        "smartcontracts::ivm::host::output_measurement_tests::interrupted_staged_syscall_keeps_the_prior_effect_and_prevents_export",
        "smartcontracts::ivm::host::output_measurement_tests::measurement_failures_survive_nested_rollback_and_limit_reconfiguration",
        "smartcontracts::ivm::host::output_measurement_tests::prior_output_limit_refusal_stops_the_encoder_before_local_work",
        "smartcontracts::ivm::host::output_measurement_tests::real_map_scratch_refusal_keeps_original_owner_and_prevents_artifact_export",
        "smartcontracts::ivm::host::output_measurement_tests::refused_staged_suffix_retains_the_budget_fault_and_no_partial_effects",
        "smartcontracts::ivm::host::output_measurement_tests::staged_effects_restore_the_prefix_and_accounting_before_a_successful_retry",
        "smartcontracts::ivm::host::output_measurement_tests::unfinished_child_blocks_root_exports_and_rollback_restores_the_definition_boundary",
        "smartcontracts::ivm::host::tests::dispatched_failed_query_consumes_its_fail_closed_reserve",
        "smartcontracts::ivm::host::tests::exact_json_getters_accept_only_canonical_strings_through_ledger_host",
        "smartcontracts::ivm::host::tests::execute_query_rejects_oversized_singular_response_before_output_allocation",
        "smartcontracts::ivm::host::tests::execute_query_syscall_returns_norito_response_and_gas",
        "smartcontracts::ivm::host::tests::full_width_int_pointer_codec_roundtrips_through_ledger_host",
        "smartcontracts::ivm::host::tests::generic_verify_proof_syscall_reports_registry_precheck_errors",
        "smartcontracts::ivm::host::tests::input_publish_tlv_is_forwarded_to_default_host",
        "smartcontracts::ivm::host::tests::native_event_local_capacity_refusal_has_no_effect_and_retries_with_original_budget",
        "smartcontracts::ivm::host::tests::production_dispatch_tests::ledger_entrypoint_tracks_each_context_and_clears_after_rebind",
        "smartcontracts::ivm::host::tests::production_dispatch_tests::ledger_json_build_checks_schema_words_and_publishes_exact_fields",
        "smartcontracts::ivm::host::tests::production_dispatch_tests::ledger_json_getters_distinguish_absence_from_wrong_type",
        "smartcontracts::ivm::host::tests::production_dispatch_tests::ledger_uid_quote_counts_only_member_balances_and_requires_live_grant",
        "smartcontracts::ivm::host::tests::production_typed_state_map_scans_and_writes_validate_cntr",
        "smartcontracts::ivm::host::tests::resolve_account_alias_syscall_reads_current_alias_binding",
        "smartcontracts::ivm::host::tests::sm_syscalls_ignore_local_crypto_preferences",
        "smartcontracts::ivm::host::tests::state_has_and_len_borrow_values_amid_large_unrelated_state",
        "smartcontracts::ivm::host::tests::zk_syscalls_preserve_original_decode_refusal_without_register_or_latch_publication",
        "smartcontracts::ivm::host::tests::zk_verify_batch_accepts_stark_registry_bound_envelope",
        "smartcontracts::ivm::host::uid_holding_quote::tests::quote_projection_preserves_nominal_fields_full_revision_and_optional_limit",
        "smartcontracts::ivm::host::uid_holding_quote::tests::quote_requires_authenticated_frame_before_decoding_or_returning_values",
        "smartcontracts::ivm::tests::declared_contract_abort_maps_to_manifest_authenticated_rejection",
    ),
    "iroha_core_group_03": (
        "ivm_codec_helpers::build_path_key_norito_appends_canonical_key_bytes",
        "ivm_codec_helpers::json_encode_decode_roundtrip",
        "ivm_codec_helpers::name_decode_from_norito_bytes",
        "ivm_codec_helpers::production_schema_host_rejects_unknown_and_malformed_inputs_for_canonical_syscalls",
        "ivm_codec_helpers::schema_encode_decode_roundtrip",
        "ivm_codec_helpers::schema_info_returns_registry_snapshot",
        "ivm_corehost_goldilocks::goldilocks::core_host_rejects_non_binding_goldilocks_commitments",
        "ivm_syscall_policy::allow_forwarded_alloc_in_current",
    ),
    "ivm": (
        "argument_record::tests::schema_bound_argument_syscall_preserves_original_decode_refusal_before_table_writes",
        "argument_record::tests::unaffordable_vm_dispatch_never_decodes_or_allocates_outputs",
        "core_host::tests::codec_results_spill_to_owned_heap_after_input_exhaustion",
        "core_host::tests::maximum_state_map_path_roundtrips_into_durable_state",
        "core_host::tests::oracle_schedule_json_reservation_and_debit_include_the_prepared_option_size",
        "core_host::tests::state_map_key_at_decodes_canonical_hex_and_returns_null_past_page",
        "core_host::tests::tlv_eq_syscall_compares_payloads",
        "core_host::tests::tlv_len_syscall_charges_payload_bytes",
        "host::tests::block_height_syscall_uses_configured_deterministic_value",
        "host::tests::chain_id_sysvar_charges_returned_bytes",
        "host::tests::commit_output_charges_and_copies_only_the_written_prefix",
        "host::tests::debug_log_quote_and_execution_charge_payload_bytes",
        "host::tests::default_host_runtime_helpers_charge_declared_gas",
        "host::tests::default_host_vrf_verify_status_paths_charge_bytes_and_examined_items",
        "host::tests::default_zk_syscalls_publish_nothing_for_original_decode_refusal_then_retry",
        "host::tests::state_path_from_name_is_explicit_and_state_rejects_name_carrier",
        "host::tests::state_syscalls_defer_local_decode_refusal_without_mutation",
        "host::tests::time_syscalls_use_configured_deterministic_value",
        "host::tests::unaffordable_signature_syscall_preserves_inputs_before_dispatch",
        "host::tests::vm_dispatched_vrf_batch_success_refunds_reserved_tail",
        "ivm::tests::runtime_memory::funded_non_zk_merkle_syscall_defers_on_pool_admission_and_replays_whole",
        "json::tests::build_json_orders_keys_and_converts_amount_and_bytes",
        "json::tests::typed_getters_emit_all_norito_outputs_canonically_under_alternate_flags",
        "json::tests::typed_string_and_bool_getters_read_exact_json_types",
        "mock_wsv::tests_null_decode::contract_context_byte_outputs_have_exact_gas_quotes_and_canonical_address_bytes",
        "mock_wsv::tests_null_decode::debug_log_syscall_accepts_current_kotodama_payloads_and_charges_bytes",
        "mock_wsv::tests_null_decode::decode_syscalls_accept_null_pointers",
        "state_scan::tests::cursor_survives_deletion_and_reads_current_inter_page_insertions",
    ),
    "ivm_group_02": (
        "core_host_json_schema_syscalls::json_get_asset_definition_id_reads_address_literals",
        "core_host_json_schema_syscalls::json_get_blob_hex_accepts_canonical_lowercase_hex",
        "core_host_json_schema_syscalls::json_object_builders_roundtrip_i64_and_account_id",
        "core_host_json_schema_syscalls::json_set_account_id_accepts_input_heap_and_literal_pointers",
        "core_host_json_schema_syscalls::json_set_i64_accepts_input_heap_and_literal_pointers",
    ),
    "ivm_group_03": (
        "dynamic_memory::test_heap_growth_allocation",
        "host_roundtrip::host_roundtrip",
    ),
    "ivm_group_04": (
        "kotodama_sm_syscalls::kotodama_sm2_verify_accepts_valid_signature",
        "kotodama_sm_syscalls::kotodama_sm3_hash_returns_expected_digest",
        "kotodama_sm_syscalls::kotodama_sm4_ccm_open_returns_plaintext",
        "kotodama_sm_syscalls::kotodama_sm4_ccm_seal_matches_vector",
        "kotodama_sm_syscalls::kotodama_sm4_gcm_open_returns_plaintext",
        "kotodama_sm_syscalls::kotodama_sm4_gcm_seal_matches_vector",
    ),
    "ivm_group_07": (
        "privacy_enforcement::valcom_declassifies_matching_private_operands",
    ),
    "ivm_group_08": (
        "syscalls::debug_print_is_handled_by_default_host",
        "syscalls::hash_syscalls_return_expected_digest_blobs",
        "syscalls::syscall_abort_marks_failure",
        "syscalls::syscall_exit_halts_execution",
        "syscalls::test_execution_summary_syscall_returns_deterministic_summary",
        "syscalls::test_get_merkle_path_syscall",
        "syscalls::test_get_merkle_path_syscall_out_of_bounds",
        "syscalls_compact_end2end::compact_proof_decodes_and_verifies",
        "syscalls_register_compact::register_compact_proof_decodes_and_verifies",
        "verify_signature_tlv::syscall_verify_signature_secp256k1_via_tlv",
    ),
    "ivm_group_09": (
        "vrf_verify_syscall::syscall_vrf_verify_normal_returns_expected_output",
    ),
}
# Preserve broad discovery for future probes and require each reviewed full
# name independently. A substring match alone cannot replace a missing case.
for _target, _cases in HOST_BEHAVIOR_TESTS.items():
    _filters = SCENARIOS.get(_target, ())
    SCENARIOS[_target] = _filters + tuple(
        case for case in _cases if not any(selector in case for selector in _filters)
    )
    REQUIRED_TESTS[_target] = set(REQUIRED_TESTS.get(_target, ())).union(_cases)

CHARGES = [("hajimari", "Applied"), ("tick", "Applied"), ("tick", "Applied"),
           ("tick", "Rejected"), ("open_escrow", "Applied"), ("deposit", "Applied"),
           ("release_if_ready", "Applied"), ("release_if_ready", "Rejected")]


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def revision() -> str:
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()


# Inputs outside the workspace source roots below. Keep these aligned with
# Cargo dep-info for deploy and the contract, Core and network test binaries.
EXTERNAL_SOURCE_INPUTS = (
    "artifacts/poseidon/constants.ron", "codec/rans/tables/rans_seed0.toml",
    "fixtures/oracle", "scripts/contract_tooling/artifact-lock.json",
    # The shipping dependency has its own workspace. Exclude device builds and outputs.
    "experiments/kagemusha-spartan/Cargo.toml", "experiments/kagemusha-spartan/src",
    "experiments/kagemusha-spartan/fixtures/credential-source-vectors.txt",
    # Direct core_api embeds, integration library fixtures and Kotodama test inputs.
    "defaults/executor.to", "fixtures/sorafs_manifest/provider_admission/envelope_v1.to",
    "fixtures/sorafs_manifest/por/challenge_v1.to", "fixtures/sorafs_manifest/por/proof_v1.to",
    # Kagami embeds both sets of network templates in the deploy executable.
    "configs/soranexus/nexus",
    "configs/soranexus/taira",
    # Compiler and admission tests share Rust sources, bytecode and execution observations.
    "fixtures/kotodama",
    "fixtures/numeric_v1_golden.json",
    "mochi/fixtures/proofs",
    "javascript/iroha_js/test/fixtures/current_rust_contract_artifact.json",
    "specs/kotodama_grammar.md",
    "specs/kotodama_examples.md",
    "tools/kotodama_linguist/grammar-repo/syntaxes/kotodama.tmLanguage.json",
    # Core and IVM test binaries embed these inputs even under a narrow test filter.
    "fixtures/account/gost256a_public_key.hex",
    "fixtures/core",
    "fixtures/governance/anonymous_ballot_http_v1/attempt.nrt",
    "fixtures/iso20022",
    "fixtures/kagemusha/wallet_v1_vectors.json",
    "fixtures/musubi/sdk_v1.json",
    "fixtures/poseidon",
    "fixtures/sccp/bls_consensus_rust_v1.json",
    "fixtures/soracloud/agent_apartment_manifest_v1.json",
    "fixtures/soracloud/sora_deployment_bundle_v1.json",
    "fixtures/sorafs_gateway/1.0.0/manifest_v1.to",
    "fixtures/sorafs_manifest/provider_admission/advert_v1.to",
    "fixtures/sumeragi/taira-adoption",
    "generatediso20022.md",
    "python/iroha_python/iroha_python_rs/src/scheduled_lifecycle_supported_pairs.rs",
    "specs/runtime_baseline_catalog.json",
    "specs/runtime_baseline_storage_layouts.tsv",
    "specs/runtime_pq_genesis_storage_layouts.tsv",
    "specs/runtime_successor_storage_layouts.tsv",
    "specs/state_table_inventory.json",
    # Repository artifact cases read the source and bytecode named by the inventory.
    "scripts/ivm_artifacts.tsv",
    "demo/authority_probe.ko",
    "demo/authority_probe.to",
    "demo/irohaswap.to",
    "demo/ivm_smoke.ko",
    "demo/ivm_smoke.to",
    "demo/prediction_market.ko",
    "demo/prediction_market.to",
    "demo/transfer.to",
    "examples/hello",
    "examples/map",
    "examples/nft",
    "examples/transfer",
)


def sources() -> str:
    """Hash tracked and new source files, including dirty content and names."""
    names = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z", "--",
         "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo", "crates", "integration_tests",
         "formal/lean", "vendor", "scripts/qualify_kotodama.py", *EXTERNAL_SOURCE_INPUTS], cwd=ROOT,
    )
    result = hashlib.sha256()
    for name in sorted(set(names.split(b"\0")) - {b""}):
        path = ROOT / os.fsdecode(name)
        if path.is_file():
            result.update(name + b"\0" + bytes.fromhex(digest(path)))
    return result.hexdigest()


def cargo_target(name: str) -> tuple[str, Path]:
    """Identify the workspace source and target kind for each acceptance executable."""
    if name == "cli_smoke":
        return "test", ROOT / "crates/kotodama_toolchain/tests/cli_smoke.rs"
    if name in {"iroha_core", "ivm", "ivm_abi", "kotodama_lang", "kotodama_toolchain"}:
        return "lib", ROOT / "crates" / name / "src/lib.rs"
    if name in {"core_api", "sumeragi"}:
        return "test", ROOT / "integration_tests/tests" / f"{name}.rs"
    owner, _, number = name.partition("_group_")
    if owner in {"iroha_core", "ivm"} and re.fullmatch(r"[0-9]{2}", number):
        return "test", ROOT / "crates" / owner / "tests/grouped" / f"group_{number}.rs"
    sources = {
        "koto": "crates/kotodama_toolchain/src/bin/koto.rs",
        "iroha3d": "crates/irohad/bins/src/bin/iroha3d.rs",
        "kagami": "crates/iroha_kagami/src/main.rs",
    }
    if name not in sources:
        raise ValueError(f"unknown qualification target {name}")
    return "bin", ROOT / sources[name]


def programs(cargo: list[str], args: str, target: Path, required: set[str]) -> dict[str, Path]:
    """Use only executable paths emitted by this successful Cargo invocation."""
    output = subprocess.check_output(
        [*cargo, *args.split(), "--target-dir", target, "--message-format=json-render-diagnostics"],
        cwd=ROOT,
    )
    # Cargo also builds the actual CLI used by env!("CARGO_BIN_EXE_koto")
    # in cli_smoke. Record it separately from both the unit runner and deploy.
    testing = args.startswith("test ")
    expected = required | ({"test-bin/koto"} if testing and "cli_smoke" in required else set())
    selection: dict[str, Path] = {}
    for line in output.splitlines():
        message = evidence_json(line)
        if message["reason"] != "compiler-artifact" or not message.get("executable"):
            continue
        artifact = message["target"]
        name = artifact["name"]
        if name == "koto" and "test-bin/koto" in expected and message["profile"].get("test") is False:
            name = "test-bin/koto"
        elif name not in required or message["profile"].get("test") is not testing:
            continue
        kind, source = cargo_target(artifact["name"])
        if (artifact.get("kind") != [kind] or artifact.get("src_path") != str(source)):
            raise ValueError(f"unexpected Cargo target for {name}")
        path = Path(message["executable"])
        filenames = message.get("filenames")
        if (not isinstance(filenames, list) or filenames.count(str(path)) != 1
                or name in selection or not path.is_relative_to(target)
                or not path.is_file() or path.resolve(strict=True) != path):
            raise ValueError(f"ambiguous or foreign executable for {name}")
        if any(path.samefile(previous) for previous in selection.values()):
            raise ValueError(f"another Cargo target already owns the executable for {name}")
        if not args.startswith("test "):
            # Cargo honors environmental profile overrides even with --profile deploy.
            # Check what Cargo actually produced, independently of the test graph.
            profile = message["profile"]
            if (args != BIN_ARGS or path.parent.name != "deploy"
                    or profile.get("opt_level") != "3" or profile.get("debug_assertions") is not False):
                raise ValueError(f"{name} lacks the expected optimized deploy profile")
        selection[name] = path
    if expected != selection.keys():
        raise ValueError(f"missing executables {sorted(expected - selection.keys())}")
    return selection


# This release probe has one fixed driver. Derive its expected work independently
# of the counts and titles asserted in the report. A missing goal can otherwise
# disappear from both the entry counts and the proof totals.
DRAIN_COMPARISONS = (
    "the bytecode returns wherever the source returns",
    "the bytecode returns only where the source returns",
    "the bytecode rejects with the error of the source",
    "the result is the source result",
    "`pending` is left as the source leaves it",
    "the queued ledger effects are those of the source",
)
DRAIN_UNITS = {
    ("progress", "finishes"): (
        ("progress", "unfolded tick decreases pending without going negative"),
        ("driver-return", "tick returns successfully and satisfies modeled commit conditions whenever pending > 0"),
    ),
    ("hajimari", "hajimari"): (("ensures", "pending == 2"), ("invariant", "finishes: pending >= 0")),
    ("kotoage", "tick"): (
        ("arithmetic", "subtraction stays in the `int` domain"),
        ("ensures", "pending == old(pending) - 1"),
        ("invariant", "finishes: pending >= 0"),
        ("progress", "finishes: pending decreases when positive and stays zero"),
    ),
    **{("bytecode", name): tuple(("bytecode", title) for title in DRAIN_COMPARISONS)
       for name in ("hajimari", "tick")},
}
DRAIN_ASSUMPTIONS = [
    "progress `finishes` for rank `pending` assumes a fixed active code selection. While work remains, "
    "authorized `tick` submissions must eventually be scheduled with enough resources "
    "and their effects must eventually settle. Rejections and rollbacks do not count. "
    "Under these assumptions the rank reaches zero within its starting value in settled "
    "driver calls and stays zero",
    "invariants cover fresh deployment only. For replacement, supply --upgrade-from "
    "to check retained state or define a kaizen that establishes the invariants",
    "executable ledger reads use the invocation snapshot. Ledger postconditions project "
    "queued principal effects conditional on successful settlement. Host authorization, "
    "admission fees, network fees, triggers and final settlement need separate checks",
    "the bytecode comparison covers executions that do not run out of gas, memory, stack "
    "or state size, and assumes that every durable scalar exists at the entries other than "
    "`hajimari`",
]


def exact_counts(actual: dict, expected: dict[str, int]) -> bool:
    """Require the exact integer fields, excluding equivalent floats and booleans."""
    return actual == expected and all(type(n) is int for n in actual.values())


def validate_driver_units(document: dict) -> None:
    """Match every Drain claim and certificate summary emitted by the checked process."""
    pending = {("hajimari", "hajimari"): 0, ("kotoage", "tick"): 1}
    for entry in document["entries"]:
        key = (entry["kind"], entry["name"])
        if key not in pending or entry["success"] != "model" or entry.get("implicit_faults") is not True:
            raise ValueError("missing or invalid Drain entry")
        counts = {k: v for k, v in entry.items() if k not in {"name", "kind", "success", "implicit_faults"}}
        if not exact_counts(counts, {
            "requires": pending.pop(key), "ensures": 1, "nontrivial_ensures": 1,
            "invariants": 1, "transitions": 0, "source_obligations": len(DRAIN_UNITS[key]),
            "bytecode_obligations": len(DRAIN_COMPARISONS),
        }):
            raise ValueError("incomplete Drain entry coverage")
    if pending or document.get("assumptions") != DRAIN_ASSUMPTIONS:
        raise ValueError("missing Drain entry or changed proof assumptions")

    remaining = DRAIN_UNITS.copy()
    for unit in document["units"]:
        name = unit["name"]
        claims = remaining.pop((unit["kind"], name), None)
        goals = unit["obligations"]
        if not claims or len(goals) != len(claims):
            raise ValueError("incomplete Drain proof units")
        for index, ((kind, title), goal) in enumerate(zip(claims, goals, strict=True)):
            certificate = goal.get("certificate")
            if (goal.get("id") != f"Drain::{name}/{kind}/{index}"
                    or goal.get("kind") != kind or goal.get("title") != title
                    or goal.get("status") != "proved"
                    or goal.get("counterexample", False) is not None or goal.get("detail", False) is not None
                    or not isinstance(certificate, dict) or set(certificate) != {"nodes", "digest"}
                    or type(certificate["nodes"]) is not int or certificate["nodes"] <= 0
                    or not isinstance(certificate["digest"], str)
                    or not re.fullmatch(r"[0-9a-f]{63}[13579bdf]", certificate["digest"])):
                raise ValueError(f"inconsistent Drain certificate for {name} goal {index}")
    totals = {"proved": sum(map(len, DRAIN_UNITS.values())), "refuted": 0, "unknown": 0, "unsupported": 0}
    if remaining or not exact_counts(document["totals"], totals):
        raise ValueError("inconsistent Drain proof totals")


def driver_proof(document: dict) -> str:
    """Require the strict source, Lean and bytecode checks, plus a scoped return bound."""
    subject = document["subject"]
    if (document["schema"] != "iroha.proof_report.v1" or document["specified"] is not True
            or document["proved"] is not True or subject["require_coverage"] is not True
            or subject.get("kind") != "seiyaku" or subject["name"] != "Drain" or subject["host_profile"] != "iroha.ivm.c10.v1"
            or subject.get("compiler_policy") != POLICY or subject.get("queued_ledger") is not False
            or subject.get("invariant_scope") != "fresh_only"
            or subject.get("imports") != [] or subject.get("callees") != []):
        raise ValueError("missing verified Drain image")
    # --include-artifacts returns the bytes actually checked. The ledger test
    # separately admits its image through the production artifact verifier.
    encoded = subject.get("artifact_hex")
    if not isinstance(encoded, str) or not 96 < len(encoded) <= 2 * (48 + 0x100000):
        raise ValueError("missing or oversized Drain image")
    image = bytes.fromhex(encoded)
    header = b"IVM\0\1\1" + bytes(9) + b"\1" + bytes.fromhex(ABI_V1)
    if (image.hex() != encoded or not image.startswith(header)
            or subject.get("image_hash") != iroha_hash(image)):
        raise ValueError("Drain image differs from its digest or the non-ZK ABI V1 profile")
    validate_driver_units(document)
    checks = {row["name"]: row for row in document["checkers"]}
    if (set(checks) != {"kotodama-kernel", "lean", "ivm-bytecode", "ivm-return-gas"}
            or len(checks) != len(document["checkers"])
            or any(row["status"] != "checked" for row in checks.values())
            or checks["lean"].get("version") != "4.30.0"
            or any(checks[name].get("version") != "1" for name in ("kotodama-kernel", "ivm-bytecode"))
            or not exact_counts(checks["ivm-bytecode"]["functions"], {"total": 2, "validated": 2})):
        raise ValueError("incomplete proof or bytecode comparison")
    gas = checks["ivm-return-gas"]
    fields = {"name", "version", "status", "scope", "outcomes", "limit", "schedule_hash",
              "entries", "detail", "pricing_hash"}
    if (set(gas) != fields | PREPARED_INPUTS.keys()
            or gas["version"] != "1" or gas["detail"] is not None
            or gas["scope"] != "prepared_root_return"
            or gas["outcomes"] != "normal_return_including_err"
            or type(gas["limit"]) is not int or gas["limit"] != GAS_LIMIT
            or gas["schedule_hash"] != SCHEDULE or gas["pricing_hash"] != pricing_hash()
            or any(type(gas[key]) is not int or gas[key] != value
                   for key, value in PREPARED_INPUTS.items())
            or sorted(row["name"] for row in gas["entries"]) != ["hajimari", "tick"]
            or any(set(row) != {"name", "status", "upper_bound", "argument_record_upper_bound"}
                   or row["status"] != "checked" or type(row["upper_bound"]) is not int
                   or not 0 < row["upper_bound"] <= GAS_LIMIT
                   or type(row.get("argument_record_upper_bound")) is not int
                   or row["argument_record_upper_bound"] != 0
                   for row in gas["entries"])):
        raise ValueError("missing prepared-call return bound")
    return subject["image_hash"]


def marked_hash(digest: bytes) -> str:
    """Apply the wire marker used by iroha_crypto::Hash."""
    marked = bytearray(digest)
    marked[-1] |= 1
    return marked.hex()


def iroha_hash(data: bytes) -> str:
    return marked_hash(hashlib.blake2b(data, digest_size=32).digest())


def pricing_hash() -> str:
    """Bind the reviewed prepared-call inputs without changing the installed schedule."""
    inputs = b"".join(name.encode("ascii") + b"\0" + value.to_bytes(8, "little")
                      for name, value in PREPARED_INPUTS.items())
    # Reconstruct the exact decimal scaling table without parsing the Rust source.
    widths = b"".join((10 ** exponent).bit_length().to_bytes(2, "little") for exponent in range(57))
    return iroha_hash(b"kotodama-prepared-pricing-v1\0" + bytes.fromhex(SCHEDULE)
                      + inputs + b"numeric_pow10_bit_lengths\0" + widths)


def driver_graph_hash(source: bytes) -> str:
    """Replay ModuleBuildGraph::fingerprint for the single-file Drain graph."""
    # No companions, imported artifacts, import bindings or locked packages.
    zero = bytes(8)
    fields = (b"drain.ko", source, zero, b"compiled-contract-interfaces", zero, zero, zero)
    return iroha_hash(b"kotodama-source-graph-v1\0" + b"".join(
        len(field).to_bytes(8, "little") + field for field in fields))


def evidence_json(data: bytes):
    """Reject ambiguous evidence, including duplicated keys inside certificates."""
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f"duplicate evidence key {key}")
            result[key] = value
        return result

    def invalid(value):
        raise ValueError(f"invalid evidence number {value}")

    return json.loads(data, object_pairs_hook=unique, parse_constant=invalid)


def check_files(output: Path, expected: dict[str, str]) -> None:
    """Ensure each retained file still contains the bytes used to issue its result."""
    for name, sha256 in expected.items():
        path = output / name
        if path.is_symlink() or not path.is_file() or digest(path) != sha256:
            raise ValueError(f"qualification evidence changed: {name}")


def prove(koto: Path, output: Path, env: dict[str, str]) -> tuple[str, str, str]:
    project = ROOT / "formal/lean"
    source = ROOT / "integration_tests/tests/threshold_escrow/drain.ko"
    report = output / "driver.proof.json"
    if os.path.lexists(report):
        raise ValueError("Drain proof report already exists")
    with (output / "proof.log").open("x+b") as stream:
        for command in [["lake", "build", "Kotodama"], ["lake", "env", "leanchecker", "Kotodama"]]:
            subprocess.run(command, cwd=project, env=env, check=True,
                           stdout=stream, stderr=subprocess.STDOUT)
        result = subprocess.run(
            [koto, "verify", "--format", "json", "--bytecode", "--require-coverage", "--include-artifacts", "--max-ivm-return-gas",
             str(GAS_LIMIT), "--lean", project, "--report", report, source.name],
            cwd=source.parent, env=env, stdout=subprocess.PIPE, stderr=stream,
        )
        stream.write(result.stdout)
        result.check_returncode()
        stream.seek(0)
        proof_log = hashlib.file_digest(stream, "sha256").hexdigest()
    # koto renders the document once for both outputs. Bind the result to this
    # process before trusting even a structurally valid summary in the file.
    if report.is_symlink() or not report.is_file() or report.read_bytes() != result.stdout:
        raise ValueError("Drain proof report differs from the verifier output")
    raw = result.stdout
    document = evidence_json(raw)
    subject = document["subject"]
    # BuildDriver::for_current_executable fingerprints the entire compiler.
    # Different compilers and different specifications can produce the same image.
    with koto.open("rb") as stream:
        compiler = hashlib.file_digest(stream, lambda: hashlib.blake2b(b"kotodama-toolchain-v1\0", digest_size=32))
    data = source.read_bytes()
    if (subject.get("source") != source.name or subject.get("source_hash") != iroha_hash(data)
            or subject.get("graph_hash") != driver_graph_hash(data)
            or subject.get("compiler") != marked_hash(compiler.digest())):
        raise ValueError("Drain proof inputs differ from the selected source or compiler")
    return driver_proof(document), hashlib.sha256(raw).hexdigest(), proof_log


def manifest_hash(digest: str) -> str:
    """Format a canonical Norito hash literal, including its CRC-16 checksum."""
    literal = f"hash:{digest.upper()}"
    return f"{literal}#{binascii.crc_hqx(literal.encode('ascii'), 0xffff):04X}"


def publication(koto: Path, output: Path, env: dict[str, str], driver: str,
                proof_sha256: str) -> tuple[int, dict[str, str]]:
    """Publish at the tightest reported limit, then refuse a smaller limit on the same cache."""
    evidence = {"driver.proof.json": proof_sha256}
    report = output / "driver.proof.json"
    if report.is_symlink() or not report.is_file():
        raise ValueError("Drain proof changed before publication")
    raw = report.read_bytes()
    document = evidence_json(raw)
    if hashlib.sha256(raw).hexdigest() != proof_sha256 or driver_proof(document) != driver:
        raise ValueError("Drain proof changed before publication")
    price = next(c for c in document["checkers"] if c["name"] == "ivm-return-gas")
    maximum = max(e["upper_bound"] for e in price["entries"])
    for name, limit in (("published", maximum), ("refused", maximum - 1)):
        image = output / f"{name}.to"
        manifest = output / f"{name}.manifest.json"
        log = output / f"{name}.log"
        if any(os.path.lexists(path) for path in (image, manifest, log)):
            raise ValueError(f"existing Drain outputs for {name}")
        result = subprocess.run(
            [koto, "build", "--format", "json", "--require-coverage",
             "--max-ivm-return-gas", str(limit), "--target-dir", output / "build-cache",
             "--out", image, "--manifest-out", manifest, "drain.ko"],
            cwd=ROOT / "integration_tests/tests/threshold_escrow", env=env,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        with log.open("xb") as stream:
            stream.write(result.stdout)
        evidence[log.name] = hashlib.sha256(result.stdout).hexdigest()
        if name == "published":
            if (result.returncode or not image.is_file() or not manifest.is_file()
                    or image.is_symlink() or manifest.is_symlink()):
                raise ValueError("missing regular Drain publication outputs")
            image_bytes = image.read_bytes()
            if image_bytes.hex() != document["subject"]["artifact_hex"]:
                raise ValueError("published Drain differs from the checked bytes")
            # contract_code_hash and the proof report's raw image hash have
            # different domains. Bind both to the entire checked image.
            code = iroha_hash(b"iroha:ivm:contract-artifact:v1\0" + image_bytes)
            manifest_bytes = manifest.read_bytes()
            published = evidence_json(manifest_bytes)
            evidence[image.name] = hashlib.sha256(image_bytes).hexdigest()
            evidence[manifest.name] = hashlib.sha256(manifest_bytes).hexdigest()
            if (not isinstance(published, dict) or published.get("seiyaku_name") != "Drain"
                    or published.get("code_hash") != manifest_hash(code)
                    or published.get("abi_hash") != manifest_hash(ABI_V1)
                    or type(published.get("features_bitmap")) is not int or published["features_bitmap"] != 0):
                raise ValueError("published Drain manifest differs from the checked image or ABI")
        else:
            if result.returncode != 8 or os.path.lexists(image) or os.path.lexists(manifest):
                raise ValueError("under-budget Drain publication was not refused cleanly")
            # E_GAS_BOUND also covers unsupported operations and missing images.
            # Require each checked entry and its actual relation to this limit.
            lines = ["drain.ko", "  prepared IVM net gas on normal return only (including Err, "
                     f"excluding traps), excluding input preparation, limit {limit}"]
            for row in price["entries"]:
                bound = row["upper_bound"]
                detail = f"at most {bound}" if bound <= limit else f"upper bound {bound} exceeds the limit"
                lines.append(f"    {row['name']}  {detail}")
            errors = evidence_json(result.stdout)
            if (not isinstance(errors, list) or len(errors) != 1 or not isinstance(errors[0], dict)
                    or errors[0].get("code") != "E_GAS_BOUND"
                    or errors[0].get("phase") != "artifact" or errors[0].get("severity") != "error"
                    or errors[0].get("message") != "\n".join(lines)
                    or not isinstance(errors[0].get("help"), str)
                    or "A normal-return bound excludes traps and peak reservations."
                    not in errors[0].get("help", "")):
                raise ValueError("missing or incorrect gas-bound diagnostic")
    check_files(output, evidence)
    return maximum, evidence


def captured_output(log: str, owner: str) -> str:
    """Read one libtest capture, excluding the closing list of passed tests."""
    sections = re.split(r"^successes:$", log, flags=re.M)
    if len(sections) != 3:
        raise ValueError("missing or ambiguous libtest output")
    blocks = re.split(r"^---- (.+) stdout ----$", sections[1], flags=re.M)
    matches = [text for name, text in zip(blocks[1::2], blocks[2::2], strict=True) if name == owner]
    if len(matches) != 1:
        raise ValueError(f"missing or duplicate output for {owner}")
    return matches[0]


def validate_counter(planned: set[str], log: str, paid_ids: set[str]) -> None:
    """Require both finalized pairs in this test's own libtest output."""
    captured = captured_output(log, COUNTER)
    if COUNTER not in planned or log.count("KOTODAMA_COUNTER") != 2:
        raise ValueError("missing or duplicate counter evidence")
    tx = r"([a-f0-9]{63}[13579bdf])"
    pairs = re.findall(r"^KOTODAMA_COUNTER height=([1-9][0-9]{0,19}) "
                       rf"alice={tx} bob={tx} keys=([0-9]+,[0-9]+) values=([0-9]+,[0-9]+) validators=4$",
                       captured, re.M)
    if [(row[3], row[4]) for row in pairs] != [("7,7", "8,8"), ("8,9", "11,13")]:
        raise ValueError("missing ordered shared and disjoint counter results")
    ids = {txid for row in pairs for txid in row[1:3]}
    # After genesis, Bob's witness, at least one upload, registration and
    # deployment must each reach Applied before the first pair is submitted.
    if len(ids) != 4 or ids & paid_ids or not 6 <= int(pairs[0][0]) < int(pairs[1][0]) < 2**64:
        raise ValueError("reused counter transaction or invalid block order")


def validate_delayed(log: str, driver: str, existing: set[str],
                     driver_gas: tuple[int, ...]) -> set[str]:
    """Bind the isolated hold to the proved image, both payments and five local replays."""
    captured = captured_output(log, DELAYED)
    lines = [line for line in captured.splitlines() if line.startswith("DELAYED_")]
    if len(lines) != 8 or log.count("DELAYED_") != 8:
        raise ValueError("missing, misplaced or duplicate delayed observer evidence")
    marked = r"([a-f0-9]{63}[13579bdf])"
    number = r"([1-9][0-9]{0,19})"
    amount = r"([1-9][0-9]{0,2}(?:\.[0-9]{0,4}[1-9])?)"
    calls = []
    for method, line in zip(("hajimari", "tick"), lines[:2], strict=True):
        row = re.fullmatch(rf"DELAYED_SETTLED method={method} tx={marked} height={number} "
                           rf"status=Applied validators=4 fee={amount} gas={number}", line)
        if (not row or int(row[4]) > GAS_LIMIT
                or Fraction(row[3]) != 1 + Fraction(int(row[4]), 20_000)):
            raise ValueError("delayed driver requires exact certified paid calls")
        calls.append(row.groups())
    # Both networks deploy the same fresh image and call hajimari and the
    # first tick without arguments. The observer hold cannot change metering.
    # Each receipt already binds its fee to its gas under the same tariff.
    if tuple(int(row[3]) for row in calls) != driver_gas:
        raise ValueError("ordinary and delayed driver charges differ")
    (init, baseline, _, _), (tick, height, fee, _) = calls
    # After genesis the driver waits for at least one upload, registration
    # and deployment in separate finalized blocks before calling hajimari.
    if (init == tick or {init, tick} & existing or not 5 <= int(baseline) == int(height) - 1 < 32):
        raise ValueError("reused or nonadjacent delayed calls")
    end = re.fullmatch(rf"DELAYED_TICK image={driver} init={init} tx={tick} baseline={baseline} height={height} "
                       rf"block={marked} context={marked} observer={marked} observer_pid={number} "
                       rf"held_ms={number} held_bytes={number} resumed_bytes={number} "
                       r"pending=2,1 validators=4 observers=1 exits=5", lines[-1])
    if not end:
        raise ValueError("wrong delayed driver, calls, rank or process closure")
    block, context, observer, pid, elapsed, held, resumed = end.groups()
    if not (int(pid) < 2**32 and 1000 <= int(elapsed) < 60_000 and int(held) < int(resumed) < 2**64):
        raise ValueError("observer hold or release failed")
    stores = set()
    anchors = set()
    for role, line in zip(["validator"] * 4 + ["observer"], lines[2:-1], strict=True):
        store = re.fullmatch(rf"DELAYED_STORE genesis={marked} peer={marked} role={role} tx={tick} "
                             rf"block={block} context={context} fee={re.escape(fee)} pending=2,1", line)
        if not store or (store[2] == observer) != (role == "observer"):
            raise ValueError("delayed replay contradicts the certified tick")
        anchors.add(store[1])
        stores.add(store[2])
    if len(stores) != 5 or len(anchors) != 1 or any(
            f"genesis={anchor}" in captured_output(log, PAID) for anchor in anchors):
        raise ValueError("delayed scenario requires five distinct stores on a fresh genesis")
    return {init, tick}


def validate(name: str, planned: set[str], log: str, driver: str | None = None) -> int:
    """Require every selected observation and return libtest's filtered count."""
    # The logger may write to stderr between the test name and its "ok".
    # --show-output ends with a separate list of every successful test.
    _, marker, closing = log.rpartition("\nsuccesses:\n")
    names, _, summary = closing.partition("\n\ntest result: ")
    observed = names.splitlines()
    result = re.fullmatch(
        rf"ok\. {len(planned)} passed; 0 failed; 0 ignored; 0 measured; "
        r"(0|[1-9][0-9]*) filtered out; finished in [0-9]+(?:\.[0-9]+)?s", summary.strip())
    if (not planned or not marker or len(observed) != len(planned)
            or set(observed) != {f"    {test}" for test in planned} or not result):
        raise ValueError(f"{name} did not pass every selected test")
    if "skipping network startup" in log or "sandboxed network restriction" in log:
        raise ValueError("network startup was skipped")
    if name == "iroha_core" and (missing := SETTLEMENT_TESTS - planned):
        raise ValueError(f"missing required Core settlement tests: {sorted(missing)}")
    if name == "iroha_core" and (missing := ORACLE_GAS_TESTS - planned):
        raise ValueError(f"missing required Oracle gas tests: {sorted(missing)}")
    if name == "iroha_core" and (missing := ORACLE_PROFILE_TESTS - planned):
        raise ValueError(f"missing required Oracle profile tests: {sorted(missing)}")
    if name == "sumeragi":
        # The restart case boots one validator twice more and the other three
        # once more. A clean exit from a different network cannot replace it.
        boots = {"four_validators_commit_a_transaction": 4,
                 "validators_restart_one_and_all": 9,
                 "a_crashed_leader_is_replaced": 4}
        if log.count("SUMERAGI_CLEAN_EXITS") != len(boots):
            raise ValueError("missing or duplicate validator process closure")
        for test, count in boots.items():
            exits = re.findall(r"^SUMERAGI_CLEAN_EXITS\b.*$", captured_output(log, test), re.M)
            if test not in planned or exits != [f"SUMERAGI_CLEAN_EXITS {count}"]:
                raise ValueError(f"missing validator process closure for {test}")
        if TRANSPORT_HOLD in planned or os.name == "posix":
            captured = captured_output(log, TRANSPORT_HOLD)
            number = r"([1-9][0-9]{0,19})"
            held = re.findall(rf"^RS16_TRANSPORT_HOLD height={number} held_ms={number} observer_pid={number} "
                              rf"admitted_rows={number} audit_lines={number}$", captured, re.M)
            closed = re.findall(r"^RS16_TRANSPORT_HOLD_CLEAN_EXITS\b.*$", captured, re.M)
            if (TRANSPORT_HOLD not in planned or len(held) != 1
                    or log.count("RS16_TRANSPORT_HOLD") != 2
                    or closed != ["RS16_TRANSPORT_HOLD_CLEAN_EXITS 5"]):
                raise ValueError("missing delayed observer or process closure")
            height, duration, pid, rows, audit = map(int, held[0])
            # The original 60-second deadline spans hold, release and the
            # final audit. Each admitted row needs its own line in addition
            # to the unique custody completion and the application record.
            if not (3 <= height < 2**64 and 1000 <= duration < 60_000 and pid < 2**32
                    and rows + 2 <= audit < 2**64):
                raise ValueError("incomplete delayed observer evidence")
        elif "RS16_TRANSPORT_HOLD" in log:
            raise ValueError("unexpected delayed observer evidence")
    if name == "core_api":
        paid = captured_output(log, PAID)
        for tag in ("KOTODAMA_PROFILE", "KOTODAMA_DRIVER", "KOTODAMA_SETTLED", "KOTODAMA_REPLAYED"):
            if log.count(tag) != paid.count(tag):
                raise ValueError(f"{tag} outside the paid fixture")
        profiles = re.findall(r"^KOTODAMA_PROFILE\b.*$", paid, re.M)
        if profiles != [f"KOTODAMA_PROFILE abi={ABI_V1} schedule={SCHEDULE} policy={POLICY} "
                        f"transfer={TRANSFER_GAS} codec={CODEC_BASE} arguments={MAX_ARGUMENT_RECORD_GAS} "
                        f"utility={VALUE_UTILITY_BASE} return_bytes={MAX_RETURN_RECORD_BYTES} "
                        f"pricing={pricing_hash()}"]:
            raise ValueError("integration profile differs from the checked compiler and gas policy")
        images = re.findall(r"^KOTODAMA_DRIVER image_hash=([a-f0-9]{64}) gas_limit=(\d+)$", paid, re.M)
        if (not driver or images != [(driver, str(GAS_LIMIT))]
                or len(re.findall(r"^KOTODAMA_DRIVER\b", paid, re.M)) != 1):
            raise ValueError("deployed driver differs from the proof")
        if PAID not in planned:
            raise ValueError("missing paid fixture")
        paid_ids, driver_gas = validate_escrow(log, paid)
        if os.name == "posix" or DELAYED in planned:
            if DELAYED not in planned:
                raise ValueError("missing delayed verified tick")
            paid_ids.update(validate_delayed(log, driver, paid_ids, driver_gas))
        elif "DELAYED_" in log:
            raise ValueError("unexpected delayed verified tick evidence")
        validate_counter(planned, log, paid_ids)
    return int(result[1])


def validate_escrow(log: str, paid: str) -> tuple[set[str], tuple[int, ...]]:
    """Reconcile both histories and return transaction IDs and the fresh driver's gas prefix."""
    # The single-use escrow cannot both release and refund. Require a fresh genesis
    # and distinct signed calls, retaining the original eight-call release history.
    refunds = [("open_escrow", "Applied"), ("deposit", "Applied"),
               ("refund", "Applied"), ("refund", "Rejected")]
    flows = [("KOTODAMA", CHARGES, "10"), ("ESCROW_REFUND", refunds, "3")]
    expected = ["KOTODAMA_PROFILE", "KOTODAMA_DRIVER"]
    for prefix, calls, _ in flows:
        settled = prefix + "_SETTLED"
        expected += ([settled] * (len(calls) - 2) + ["ESCROW_RESTART", settled, settled, "ESCROW_RESTART"]
                     + ["ESCROW_STORE"] * 4 + [prefix + "_REPLAYED"] * 3)
    tagged = [line for line in paid.splitlines() if line.startswith(("KOTODAMA_", "ESCROW_"))]
    if ([line.partition(" ")[0] for line in tagged] != expected
            or any(log.count(tag) != expected.count(tag) for tag in set(expected))):
        raise ValueError("misplaced or missing paid calls, recovery evidence or replay")
    marked = r"([a-f0-9]{63}[13579bdf])"
    # Canonical quantities have at most five decimal places under this tariff.
    quantity = r"((?:0|[1-9][0-9]{0,2})(?:\.[0-9]{0,4}[1-9])?)"
    identities: set[str] = set()
    genesis_hashes: set[str] = set()
    driver_gas: tuple[int, ...] = ()
    remaining = tagged[2:]
    for prefix, calls, amount in flows:
        # Partition by production order so exchanged store or restart records
        # cannot authenticate another fixture, even when their fields match.
        count = len(calls) + 2 + 4 + 3
        flow = "\n".join(remaining[:count])
        remaining = remaining[count:]
        action = calls[-1][0]
        rows = re.findall(rf"^{prefix}_SETTLED method=([a-z_]+) tx={marked} "
                          rf"height=([1-9][0-9]?) status=(Applied|Rejected) validators=4 fee={quantity} "
                          r"gas=([1-9][0-9]{0,7})$", flow, re.M)
        if [(r[0], r[3]) for r in rows] != calls:
            raise ValueError("missing authenticated paid call")
        # Both deployments finalize at least one upload, registration and
        # deployment separately. Escrow also waits for ledger setup, grants
        # from two owners and its constructor. Count from the previous call
        # (genesis on a fresh network), allowing extra blocks for more chunks.
        setup_blocks = {"hajimari": 3, "open_escrow": 7}
        last = 1
        for method, tx, height, _, fee, gas in rows:
            if tx in identities or not last + setup_blocks.get(method, 0) < int(height) <= 32:
                raise ValueError("reused transaction or invalid retained height")
            if not 0 < int(gas) <= GAS_LIMIT or Decimal(fee) != 1 + int(gas) * Decimal("0.00005"):
                raise ValueError("fee inconsistent with certified gas")
            identities.add(tx)
            last = int(height)
        if prefix == "KOTODAMA":
            # Subsequent ticks have a different rank or reject at zero.
            driver_gas = tuple(int(row[5]) for row in rows[:2])
        deposit, close, retry = rows[-3:]
        tip = retry[2]
        boots = re.findall(rf"^ESCROW_RESTART method={action} genesis={marked} tx={marked} "
                           r"height=([1-9][0-9]?) validators=4 exits=4$", flow, re.M)
        if len(boots) != 2:
            raise ValueError("missing full restarts on funded and terminal escrow")
        genesis = boots[0][0]
        if genesis in genesis_hashes or boots != [(genesis, r[1], r[2]) for r in (deposit, retry)]:
            raise ValueError("restart belongs to another network or paid call")
        genesis_hashes.add(genesis)
        stores = re.findall(rf"^ESCROW_STORE method={action} genesis={genesis} peer={marked} "
                            rf"tip={tip} block={marked} deposit={deposit[1]} close={close[1]} "
                            rf"retry={retry[1]} rows=3 exits=1$", flow, re.M)
        if len(stores) != 4 or len({p for p, _ in stores}) != 4 or len({b for _, b in stores}) != 1:
            raise ValueError("missing or inconsistent stopped validator replay")
        replay = re.findall(rf"^{prefix}_REPLAYED method=([a-z_]+) tx={marked} height=([1-9][0-9]?) "
                            rf"tip=([1-9][0-9]?) principal=([0-9]{{1,2}}) fee={quantity} "
                            rf"limit={quantity} unused={quantity}$", flow, re.M)
        if len(replay) != 3:
            raise ValueError("incomplete escrow replay")
        for receipt, audit in zip((deposit, close, retry), replay, strict=True):
            method, tx, height, status, fee, _ = receipt
            principal = amount if status == "Applied" else "0"
            if audit[:6] != (method, tx, height, tip, principal, fee):
                raise ValueError("replayed payment differs from the certified receipt or tip")
            # Alice already signed the deployment. These direct calls have
            # no first-use record, instruction price, byte price or pipeline fee.
            # The remainder is unused signed capacity. A refund returns principal.
            limit = 1 + GAS_LIMIT * Fraction("0.00005")
            if Fraction(audit[6]) != limit or limit - Fraction(audit[7]) != Fraction(fee):
                raise ValueError("unused fee limit does not reconcile with the burn")
    return identities, driver_gas


def listed_tests(output: str) -> set[str]:
    """Read one complete libtest listing without silently dropping or merging rows."""
    rows = output.splitlines()
    if not rows:
        raise ValueError("missing libtest inventory")
    total = rows.pop()
    if rows and rows[-1] == "":
        rows.pop()
    unit = "test" if len(rows) == 1 else "tests"
    if total != f"{len(rows)} {unit}, 0 benchmarks" or any(
            not re.fullmatch(r"\S+: test", row) for row in rows):
        raise ValueError("invalid libtest inventory")
    tests = {row.removesuffix(": test") for row in rows}
    if len(tests) != len(rows):
        raise ValueError("duplicate libtest case")
    return tests


def validate_execution(planned: set[str], log: str) -> None:
    """Match one serial start and successful outcome to each selected case."""
    progress, marker, captures = log.partition("\nsuccesses:\n")
    unit = "test" if len(planned) == 1 else "tests"
    if (not marker or captures.count("\nsuccesses:\n") != 1
            or re.findall(r"^running .*", progress, re.M) != [f"running {len(planned)} {unit}"]):
        raise ValueError("missing or inconsistent libtest execution header")
    remaining = planned.copy()
    pending = False
    for row in progress.splitlines():
        # Stderr can interleave the start line and its final 'ok'.
        if row.startswith("test "):
            start = re.fullmatch(r"test (\S+) \.\.\. (.*)", row)
            if pending or not start or start[1] not in remaining:
                raise ValueError("invalid or duplicate libtest execution")
            remaining.remove(start[1])
            pending = True
            row = start[2]
        if row == "ok":
            if not pending:
                raise ValueError("unexpected libtest success")
            pending = False
        elif row == "FAILED" or row.startswith("ignored"):
            raise ValueError("unsuccessful libtest execution")
    if pending or remaining:
        raise ValueError("missing libtest executions")


def suite(name: str, binary: Path, env: dict[str, str], output: Path,
          driver: str | None = None) -> tuple[int, dict[str, str]]:
    owner = name.partition("_group_")[0]
    if owner in {"koto", "cli_smoke"}:
        owner = "kotodama_toolchain"
    cwd = ROOT / ("integration_tests" if name in ("core_api", "sumeragi") else f"crates/{owner}")
    selectors = SCENARIOS[name]
    # The IvmProved refusal test requires a mandatory real network, so it is
    # intentionally ignored during ordinary cargo test runs.
    include = ["--include-ignored"] if name == "core_api" else []
    discovery = subprocess.check_output([binary, "--list", *include, *selectors],
                                        env=env, cwd=cwd, text=True)
    planned = listed_tests(discovery)
    for selector in selectors:
        if not any(selector in test for test in planned):
            raise ValueError(f"no test found for {selector}")
    if missing := REQUIRED_TESTS.get(name, set()) - planned:
        raise ValueError(f"missing required {name} tests: {sorted(missing)}")
    inventory = subprocess.check_output([binary, "--list", "--include-ignored"],
                                        env=env, cwd=cwd, text=True)
    all_tests = listed_tests(inventory)
    ignored = subprocess.check_output([binary, "--list", "--ignored"], env=env, cwd=cwd, text=True)
    normally_ignored = listed_tests(ignored)
    # A partial listing could still contain at least one hit for every selector.
    expected = {test for test in all_tests if any(selector in test for selector in selectors)}
    if planned != expected or not normally_ignored <= all_tests:
        raise ValueError(f"{name} changed during discovery")
    if name == "core_api" and IVM_PROVED_REFUSAL not in normally_ignored:
        raise ValueError("IvmProved refusal missing from the normally ignored inventory")
    if not include and planned & normally_ignored:
        raise ValueError(f"{name} selected ignored tests without --include-ignored")
    inv = output / f"{name}.inventory.json"
    inventory_bytes = (json.dumps({
        "selected": sorted(planned), "filtered": sorted(all_tests - planned),
        "normally_ignored": sorted(normally_ignored),
    }, indent=2) + "\n").encode()
    with inv.open("xb") as stream:
        stream.write(inventory_bytes)
    log = output / f"{name}.log"
    print(f"Running {len(planned)} {name} checks", flush=True)
    with log.open("x+b") as stream:
        subprocess.run([binary, "--show-output", "--test-threads=1", *include, *selectors],
                       env=env, cwd=cwd, stdout=stream, stderr=subprocess.STDOUT, check=True)
        stream.seek(0)
        log_bytes = stream.read()
    transcript = log_bytes.decode().replace("\r\n", "\n")
    validate_execution(planned, transcript)
    filtered = validate(name, planned, transcript, driver)
    if filtered != len(all_tests - planned):
        raise ValueError(f"{name} reported an inconsistent filtered count")
    return len(planned), {log.name: hashlib.sha256(log_bytes).hexdigest(),
                          inv.name: hashlib.sha256(inventory_bytes).hexdigest()}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence", type=Path, help="fresh directory for transcripts")
    parser.add_argument("--bin-target", type=Path, required=True)
    parser.add_argument("--test-target", type=Path, required=True)
    parser.add_argument("--test-cargo-config", type=Path, help="apply a Cargo profile override only to the test graph")
    args = parser.parse_args()
    output = args.evidence.resolve()
    output.mkdir(mode=0o700, parents=True, exist_ok=False)
    cargo = ["cargo"]
    if args.test_cargo_config:
        cargo += ["--config", str(args.test_cargo_config.resolve(strict=True))]
    record = {"passed": False, "revision": revision(), "cargo_lock_sha256": digest(ROOT / "Cargo.lock"),
              "sources": sources(), "checks": {}, "failures": [],
              "scope": "local_kotodama_acceptance", "binary_profile": "deploy",
              "observer_transport_hold_selected": TRANSPORT_HOLD in SCENARIOS["sumeragi"],
              "signatures_verified": False,
              "test_cargo_config_sha256": digest(args.test_cargo_config) if args.test_cargo_config else None,
              "rustc": subprocess.check_output(["rustc", "-Vv"], cwd=ROOT, text=True).strip()}
    def save():
        (output / "qualification.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")

    def build(stage, command, arguments, target, required):
        record["stage"] = stage
        save()
        try:
            result = programs(command, arguments, target.resolve(), required)
            if record["revision"] != revision() or record["sources"] != sources():
                raise ValueError(f"source changed during {stage}")
            return result
        except (OSError, ValueError, subprocess.CalledProcessError):
            record["failures"].append(stage)
            save()
            raise

    tests = build("test build", cargo, TEST_ARGS, args.test_target, set(SCENARIOS))
    env = dict(os.environ, IROHA_TEST_REQUIRE_NETWORK="1", IROHA_TEST_NETWORK_START_ATTEMPTS="1",
               CARGO_TARGET_DIR=str(args.test_target.resolve()))
    # Match the existing four-validator native genesis construction stack.
    env["RUST_MIN_STACK"] = str(max(int(env.get("RUST_MIN_STACK", "0")), 64 * 1024 * 1024))
    env.pop("RUST_TEST_NOCAPTURE", None)
    programs_used = dict(tests)
    evidence = {}

    def identities():
        return {name: digest(path) for name, path in programs_used.items()}

    def collect(name, pending):
        try:
            count, files = pending.result()
            record["checks"][name] = count
            evidence.update(files)
        except (OSError, ValueError, subprocess.CalledProcessError) as error:
            record["failures"].append(name)
            print(f"{name} failed. {error}", file=sys.stderr, flush=True)
        save()

    record["binaries"] = identities()
    # Independent native test processes can run while Cargo finishes the daemon.
    # Run only one network suite at a time, each with one test thread.
    networks = ("core_api", "sumeragi")
    with ThreadPoolExecutor(max_workers=4) as pool:
        native = {pool.submit(suite, name, tests[name], env, output): name
                  for name in SCENARIOS if name not in networks}
        bins = build("daemon build", ["cargo"], BIN_ARGS, args.bin_target, {"iroha3d", "kagami", "koto"})
        for name, path in bins.items():
            programs_used[f"bin/{name}"] = path
            record["binaries"][f"bin/{name}"] = digest(path)
        record["stage"] = "acceptance"
        save()
        network_env = dict(env, TEST_NETWORK_BIN_IROHAD=str(bins["iroha3d"]),
                           KOTO_BIN=str(bins["koto"]), KAGAMI_BIN=str(bins["kagami"]))
        driver = None
        try:
            driver, proof_sha256, evidence["proof.log"] = prove(bins["koto"], output, network_env)
            evidence["driver.proof.json"] = proof_sha256
            record["driver_image_hash"] = driver
            record["proof_sha256"] = proof_sha256
            limit, files = publication(bins["koto"], output, network_env, driver, proof_sha256)
            evidence.update(files)
            record["publication_limit"] = limit
            record["published_sha256"] = files["published.to"]
            record["manifest_sha256"] = files["published.manifest.json"]
        except (KeyError, OSError, ValueError, subprocess.CalledProcessError) as error:
            record["failures"].append("proof")
            print(f"proof failed. {error}", file=sys.stderr, flush=True)
        for pending in as_completed(native):
            collect(native[pending], pending)
        for name in networks:
            collect(name, pool.submit(suite, name, tests[name], network_env, output, driver))
    if (record["revision"] != revision() or record["sources"] != sources()
            or record["cargo_lock_sha256"] != digest(ROOT / "Cargo.lock") or identities() != record["binaries"]
            or (args.test_cargo_config and digest(args.test_cargo_config) != record["test_cargo_config_sha256"])):
        record["failures"].append("candidate changed")
    # A later process can change or remove earlier files. Keep the hashes of
    # the validated bytes even on failure, never reissue them from a glob.
    record["inventories"] = {k: v for k, v in evidence.items() if k.endswith(".inventory.json")}
    record["transcripts"] = {k: v for k, v in evidence.items() if k.endswith(".log")}
    try:
        check_files(output, evidence)
        if any(os.path.lexists(output / name) for name in ("refused.to", "refused.manifest.json")):
            raise ValueError("under-budget publication left an artifact")
    except (OSError, ValueError) as error:
        record["failures"].append(f"evidence: {error}")
    record["passed"] = not record["failures"]
    record["stage"] = "finished"
    save()
    return 0 if record["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
