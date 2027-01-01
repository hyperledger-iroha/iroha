#!/usr/bin/env python3
"""Check a local SORA Parliament economic evidence bundle against a checkout.

This compares recorded hashes and test relationships. It cannot authenticate the
index, certify blocks, reproduce private runs, or authorize a release. Run the
Rust replay with independently obtained pins for chain verification.
"""

import argparse
import hashlib
import json
import re
from functools import lru_cache
from pathlib import Path
from typing import NamedTuple

SPEC = "specs/sora_parliament_economics.md"
STUDY = "e65d90707d576080e9b92c082980c2f6f24d146b448c615aac90b2df27d83397"
# This set is part of the review contract. Neither the measured index nor
# the intervention record can narrow it by listing fewer changes. Update the
# scope with the reviewed candidate when the underlying base changes.
REVIEWED_OVERLAY = {
    "crates/iroha/src/client/economics.rs",
    "crates/iroha/src/client/economics/commissioning.rs",
    "crates/iroha_cli/README.md",
    "crates/iroha_cli/src/gov/economics.rs",
    "crates/iroha_cli/src/gov/economics/application.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/restore.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/reimbursement.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/reimbursement/availability.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/state_execution/reserved.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/state_execution/reserved/plant.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/vectors.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/vectors/comparison_vectors.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/vectors/guidance_vectors.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/vectors/guidance_vectors/commissioning.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/vectors/settlement_vectors.rs",
    "crates/iroha_data_model/examples/economic_read_vectors.rs",
    "crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs",
    "crates/iroha_data_model/src/governance/economics/guidance/paid_cost/tests.rs",
    "crates/iroha_data_model/src/governance/economics/guidance/settlement.rs",
    "crates/iroha_data_model/src/governance/economics/guidance/settlement/tests.rs",
    "crates/iroha_data_model/src/governance/economics/order.rs",
    "crates/iroha_data_model/src/governance/economics/reads.rs",
    "crates/iroha_data_model/src/governance/economics/reads/mandate.rs",
    "crates/iroha_data_model/src/governance/economics/tests.rs",
    "fixtures/governance/economic_reads_v1.json",
    "fixtures/governance/parliament_commission_v1.nrt",
    "fixtures/governance/parliament_commissioning_v1.nrt",
    "fixtures/governance/parliament_review_terms_v1.nrt",
    "formal/lean/Iroha/Isi/Governance/Economics.lean",
    "formal/lean/ParliamentUpgrade.lean",
    "formal/lean/ParliamentUpgrade/Economics.lean",
    "formal/lean/ParliamentUpgrade/G3RustProgram.lean",
    "formal/lean/ParliamentUpgrade/PlantService.lean",
    "formal/lean/README.md",
    "formal/lean/anchors.json",
    "formal/lean/parliament_upgrade_anchors.json",
    "formal/lean/report.json",
    "integration_tests/tests/sora_parliament_enactment.rs",
    "pytests/scripts/parliament_g3_refinement_test.py",
    "pytests/test_parliament_economic_evidence.py",
    "pytests/test_parliament_economic_wire.py",
    "scripts/formal/parliament_g3_refinement.py",
    "scripts/parliament_economic_evidence.py",
    "scripts/tests/sora_parliament_lifecycle_corridor_source_test.py",
    "specs/governance_api.md",
    "specs/sora_parliament_economics.md",
    "specs/zk_resource_contract.json",
}
INPUTS = REVIEWED_OVERLAY | {
    "Cargo.lock", "Cargo.toml", "integration_tests/Cargo.toml",
    "integration_tests/examples/parliament_economic_replay.rs",
    "integration_tests/tests/sora_parliament_lifecycle_smoke.rs",
    "integration_tests/tests/sora_parliament_replay.rs",
    "integration_tests/tests/sora_parliament_funded.rs",
    "scripts/parliament_funded_ledger.py", "scripts/parliament_pilot.py",
    "scripts/parliament_stress.py", "ci/check_sora_parliament_economics.sh",
    "ci/check_sora_parliament_lifecycle.sh",
}

SDK_COMMISSIONING = {
    "client::economics::commissioning::tests::" + name for name in (
        "commissioning_draft_binds_the_inspector_and_allows_the_last_on_time_block",
        "commissioning_binds_the_original_reviewer_and_next_inclusion_height",
        "commissioning_requires_whole_draws_within_the_original_schedule",
        "commissioning_binds_each_external_disposition_to_its_draw",
        "commissioning_fits_the_same_draws_to_principal_and_revision",
        "commissioning_distinguishes_empty_and_consent_only_imports_at_expiry",
        "commissioning_refuses_substitution_and_stale_or_inconsistent_reads",
    )
}
LABELS = {f"I{i:02}" for i in range(1, 19)} | {f"C{i}" for i in range(1, 7)} | {
    f"G{i:02}" for i in range(1, 7)
}
LIFECYCLE = """
committee_rotation::four_validator_certified_rotation_moves_mandatory_pulse_to_successor_session
failure_paths::four_validator_hidden_capacity_retains_then_releases_citizenship_bond
four_validator_economic_release_requires_a_grant_after_restart
four_validator_mandatory_npos_beacon_fails_closed_below_threshold
four_validator_mandatory_npos_epoch_boundary_threshold_beacon_release_gate
four_validator_pending_parliament_request_never_blocks_unrelated_work_or_restart
four_validator_public_finding_no_result_retries_take_later_native_slots
funded::four_validator_i18_funded_samples_and_replayed_draw
parliament_network_corridor_has_no_legacy_or_consensus_bypass_surface
support::enactment::evidence::tests::admission_requires_fresh_requests_from_the_control_signer
support::enactment::evidence::tests::fee_funding_binds_amount_denomination_and_unique_roles
support::enactment::evidence::tests::i18_replay_reconciles_locks_and_beneficiaries_even_if_supply_is_unchanged
support::status_retry_accepts_only_typed_busy_or_deadline_inside_the_window
support::submission::tests::only_exact_query_capacity_backpressure_is_retried
support::submission::tests::parliament_artifacts_bind_identity_and_current_abi_before_submission
""".split()

# One instrumented build can contain several switches in a single file. Each
# control pins its own switch sites and the full libtest names selected for it.
# Add new controls here. Tests spanning crates have one run per selected suite.
ROLL_FILE = "crates/iroha_data_model/src/governance/economics/roll.rs"
LINEAGE_FILE = "crates/iroha_core/src/governance/economic_authority/lineage.rs"
AUTHORITY_ROLL_FILE = "crates/iroha_core/src/governance/economic_authority/roll.rs"
OFFICES_FILE = "crates/iroha_core/src/governance/economic_authority/offices.rs"
OFFICE_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs"
AUTHORITY_FILE = "crates/iroha_core/src/governance/economic_authority.rs"
BALLOT_FILE = "crates/iroha_core/src/governance/parliament_anonymous/economic.rs"
TABLES_FILE = "crates/iroha_core/src/state/parliament_anonymous_tables.rs"
BINDINGS_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs"
RESTORE_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance/restore.rs"
BOOK_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs"
PAYOUT_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance/payout.rs"
JOURNAL_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance/journal.rs"
FINANCE_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs"
ASSET_FILE = "crates/iroha_core/src/smartcontracts/isi/asset.rs"
LOAN_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs"
PETITION_FILE = "crates/iroha_core/src/governance/economic_participation/petition.rs"
BACKING_FILE = "crates/iroha_core/src/governance/economic_participation/backing.rs"
ORDER_FILE = "crates/iroha_data_model/src/governance/economics/order.rs"
ORIGIN_FILE = "crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs"
MANDATE_FILE = "crates/iroha_data_model/src/governance/economics/reads/mandate.rs"
SETTLEMENT_FILE = "crates/iroha_data_model/src/governance/economics/guidance/settlement.rs"
READS_FILE = "crates/iroha_data_model/src/governance/economics/reads.rs"
PAID_COST_FILE = "crates/iroha_data_model/src/governance/economics/guidance/paid_cost.rs"

MOTION = "governance::parliament_anonymous::motion_tests::"
AUTHORITY = "governance::economic_authority::tests::"
PARTICIPATION = "governance::economic_participation::tests::"
ROLL = "governance::economics::roll::tests::"
GUIDANCE = "smartcontracts::isi::producer_finance::tests::vectors::guidance_vectors::"
PLANT = GUIDANCE + "commissioning::"
EXECUTION = "smartcontracts::isi::producer_finance::tests::state_execution::"
FINANCE_TESTS = "smartcontracts::isi::producer_finance::tests::"
FINANCE = "smartcontracts::isi::producer_finance::"

ROLL_TOO_SMALL = MOTION + "a_roll_on_which_one_absent_person_decides_is_refused_with_the_reason"
JURY_CAP = ROLL + "an_assembly_seats_a_third_and_one_absent_person_stops_neither_jury"
JURY_24 = MOTION + "juries_fit_24_citizens"
JURY_30 = MOTION + "juries_fit_30_citizens"
SMALL_TARGETS = ROLL + "small_general_targets_stay_and_a_jury_of_three_is_refused"
THREE_STALL = ROLL + "a_jury_of_three_would_stop_on_one_absence"
SEAT_WEEK = MOTION + "citizens_have_seven_days_to_take_their_seat_in_the_vote"
ALL_SEATS = ROLL + "the_vote_of_all_citizens_seats_the_whole_roll_for_seven_days"
ROLL_LEFT = MOTION + "fewer_than_two_thirds_of_the_roll_cannot_open_the_vote"
REPRESENTATIVE = MOTION + "a_roll_that_no_longer_stands_for_the_citizens_cannot_open_their_vote"
ROLL_QUORUM = MOTION + "the_vote_of_all_citizens_needs_two_thirds_of_the_roll_and_not_everyone"
NO_RETRY = MOTION + "a_no_ends_the_motion_and_the_next_round_waits_90_days"
FINAL_ASSENT = MOTION + "a_no_and_a_narrow_yes_of_all_citizens_are_final"
CLOSE_LIMIT = MOTION + "the_vote_of_all_citizens_closes_within_90_days"
REPEAT_LIMIT = MOTION + "an_assembly_without_enough_ballots_may_be_repeated_until_the_next_round_begins"
LAST_VOTE = MOTION + "the_next_round_counts_from_the_last_vote_that_opened"
MOTION_SPAM = MOTION + "junk_motions_cannot_take_the_slot_of_a_motion_that_is_under_way"
ONE_SLOT = MOTION + "a_network_with_one_slot_can_still_decide_a_motion"
REPEAT_ROLL = MOTION + "a_repeated_assembly_keeps_the_roll_of_the_first_draw"
MEMBERSHIP_CHANGES = MOTION + "one_account_that_registers_or_leaves_between_stages_blocks_nothing"
REDRAW = MOTION + "an_assembly_does_not_vote_with_three_jurors_and_draws_its_jury_again"
TERMINATION = MOTION + "a_grant_and_a_termination_pass_while_citizens_join_leave_and_stay_away"
SECOND_JURY = MOTION + "a_second_assembly_needs_as_many_people_of_the_roll_as_it_seats"
CLOSED_INVITATIONS = MOTION + "an_assembly_draws_again_only_when_all_invitations_are_closed"
REQUEST_LAPSE = MOTION + "a_draw_request_after_seven_days_comes_too_late"
SIGNED_OFFICE = MOTION + "nobody_becomes_an_officer_without_signing_for_this_exact_motion"
NOMINEE_HOLD = MOTION + "a_nominee_who_signed_keeps_their_account_until_the_motion_is_over"
EXCLUSIONS = MOTION + "everyone_a_motion_excludes_keeps_their_account_while_a_vote_is_open"
ROLL_RESTART = MOTION + "a_restart_refuses_records_that_the_live_rules_refuse"
TWO_OPEN_RESTART = MOTION + "a_restart_refuses_two_open_motions_of_one_proposer"
NOMINEE_RESTART = MOTION + "a_restart_refuses_a_changed_hold_on_the_account_of_a_nominee"
RECEIPT_TIP = FINANCE + "restore::tests::i18_restore_rejects_a_receipt_beyond_the_committed_height"
ACCEPTANCE = EXECUTION + "office::c5_acceptance_binds_new_officer_to_one_text_and_round_without_moving_money"
PRODUCER_GROUP = FINANCE_TESTS + "i16_a_producer_cannot_split_live_exposure_by_relabelling_its_group"
PARTIAL_DISCHARGE = FINANCE_TESTS + "i16_group_binding_survives_partial_discharge_and_ends_at_zero"
GROUP_RESTART = FINANCE_TESTS + "i16_restore_rebuilds_producers_even_when_control_group_totals_match"
BLOCKED_PROVIDER = EXECUTION + "blocked_provider_can_still_receive_repayment_and_fee_in_reserve"
ADMIN_REFUND = EXECUTION + "reserved::disabling_incoming_transfers_keeps_the_administrators_refund_in_custody"
SUPPLIER_LIMIT = EXECUTION + "a_supplier_payment_still_obeys_the_receiving_limit"
CUSTODY_LIMIT = ("smartcontracts::isi::asset::isi::quantity_authorization::tests::"
                "economic_custody_enforces_receiving_controls_at_transfer")
OWED_RESTART = MOTION + "owed::a_restart_refuses_a_changed_or_missing_payment_that_somebody_is_owed"
ADVANCE = FINANCE + "payout::tests::c2_an_advance_requires_a_successful_transfer_before_availability"
BLOCKED_ADVANCE = EXECUTION + "reserved::advance::blocked_service_advance_does_not_count_as_prepaid_availability"
RESERVED_LEGS = FINANCE + "payout::tests::i17_replay_derives_the_reserved_owner_and_rejects_modified_legs"
COMPELLED_HEARING = FINANCE_TESTS + "civic_replay::i01_compelled_hearing_can_receive_its_budget_after_review"
MISSED_DEADLINE = PARTICIPATION + "deadline::missed_decision_deadline_allows_panel_hearing_without_party_appeal"
ABSENT_SUBSCRIBER = PARTICIPATION + "i17_nonresponding_subscriber_can_be_repaid_by_a_third_party"
UNPUBLISHED = PARTICIPATION + "i17_unpublished_hearing_has_a_terminal_deadline"
DONOR_MATURITY = PARTICIPATION + "maturity::later_duty_cannot_relock_the_second_donor_after_maturity"
PERSONAL_MATURITY = PARTICIPATION + "maturity::later_personal_obligation_delays_only_the_personal_refund"
CAMPAIGN_PULSE = AUTHORITY + "c6_grant_requires_the_first_native_pulse_after_campaign_cutoff"
RESTORED_PULSE = AUTHORITY + "c6_restored_grant_uses_its_own_native_pulse_clock"
ORDER_ID = FINANCE_TESTS + "loan_tests::an_order_identity_belongs_to_one_producer_and_facility"
OBJECTION = FINANCE_TESTS + "loan_tests::i17_an_unanswered_objection_cannot_hold_unused_funds_or_hide_the_loss"
RELEASE_WINDOW = FINANCE_TESTS + "loan_tests::i17_the_first_closed_release_window_ends_the_chance_to_start"
MATURITY = FINANCE_TESTS + "loan_tests::maturity_stays_within_the_voted_number_of_heights"
CORRECTION = FINANCE_TESTS + "g01_a_correction_that_cannot_be_assessed_closes_the_earlier_approval"
COMMISSIONING = PLANT + "g03_commissioning_survives_restore_and_suspension_without_moving_cash"
PARTIAL_PLANT = PLANT + "g03_partial_plant_expiry_cannot_start_service_or_defer_a_committed_draw"
CONSTRUCTION_STOP = PLANT + "g03_construction_long_stop_permits_workout_without_earning_a_fee"
VOLUNTARY_ARREARS = PLANT + "g03_silent_inspector_and_manager_cannot_block_voluntary_arrears_payments"
LATER_DRAW = PLANT + "g03_pending_later_draw_does_not_block_return_of_overdue_principal"
INTAKE = FINANCE + "origin::tests::g03_intake_belongs_to_one_paid_cost_mandate_and_cannot_be_replaced"
REIMBURSEMENTS = GUIDANCE + "g03_certified_reimbursements_by_priority_and_backing"
REPORTED_COUNTS = ("governance::economics::reads::mandate::tests::"
                "g03_sealed_intake_counts_only_committed_filings_at_exclusive_expiry")
DISTINCT_EVIDENCE = PLANT + "g03_commissioning_workout_and_loss_need_distinct_findings"
FEE_LAPSE = PLANT + "g03_impossible_fee_expires_once_and_reopens_the_last_unit"
PLANT_WINDOW = PLANT + "g03_plant_retains_a_committed_position_before_the_inclusive_deadline"
CONSENTS_LAPSE = PLANT + "g03_expiry_distinguishes_consents_from_an_external_pledge"
PLEDGE_HELD = ("governance::economics::guidance::settlement::tests::"
               "i13_consent_only_history_excludes_a_pledge_and_its_cancellation")
AVAILABILITY = FINANCE_TESTS + "reimbursement::availability::"
POLICY_ONCE = AVAILABILITY + "g03_replay_keeps_used_policies_across_amendments"
ORDER_HISTORY = AVAILABILITY + "g03_restore_checks_the_same_height_order_of_holds_releases_and_seals"
REVIEW_PLANT = PLANT + "g03_original_reviewer_can_commission_and_earn_the_fee"
REVIEW_OFFICER = PLANT + "g03_reviewer_waits_and_cannot_be_replaced_at_handover"
REVIEW_TERMS = PLANT + "i13_apply_binds_the_reviewer_and_the_whole_order_calendar"
REVIEW_CANCEL = PLANT + "i13_reviewer_unblocks_reserved_refunds_without_freeing_title"
REVIEW_PLEDGE = PLANT + "i13_reviewer_needs_a_late_finding_and_the_original_appointment"
REVIEW_FRESH = PLANT + "i13_compensation_and_cancellation_need_distinct_findings_in_either_order"
PLANT_READ = ("governance::economics::reads::tests::"
              "projections_bind_order_arrears_to_the_read_height_and_keep_the_last_stage")
FEASIBLE_AWARD = ("governance::economics::guidance::paid_cost::tests::"
                  "g03_only_positive_plant_awards_require_a_feasible_maturity")
RETAINED_LAPSE = PLANT + "g03_overdue_workout_retains_its_fee_lapse"
# Also require these independent forward tests in both ordinary and private baselines.
REGRESSIONS = {
    "governance::economics::reads::tests::commissioning_preserves_any_external_consent_through_the_claim_deadline",
    EXECUTION + "reserved::plant::g03_subscribed_commissioning_keeps_blocked_repayments_and_recoveries_in_custody",
    AVAILABILITY + "g03_only_title_bearing_settlements_enter_the_shared_order",
    AVAILABILITY + "g03_availability_cursor_cannot_advance_on_rollback_or_overflow",
}


class Control(NamedTuple):
    sources: frozenset[str]
    tests: frozenset[str]


def control(sources: str | tuple[str, ...], *tests: str) -> Control:
    files = (sources,) if isinstance(sources, str) else sources
    return Control(frozenset(files), frozenset(tests))


CONTROL_RULES = {
    "smallest-roll": control(ROLL_FILE, ROLL_TOO_SMALL, JURY_CAP),
    "jury-target": control(ROLL_FILE, JURY_24, JURY_30, JURY_CAP, SMALL_TARGETS, THREE_STALL),
    "one-third": control(ROLL_FILE, JURY_24, JURY_30, JURY_CAP),
    "seat-window": control(ROLL_FILE, SEAT_WEEK, ALL_SEATS),
    "two-thirds-left": control(ROLL_FILE, ROLL_LEFT),
    "representative": control(ROLL_FILE, REPRESENTATIVE),
    "whole-roll": control(AUTHORITY_ROLL_FILE, ROLL_QUORUM),
    "no-is-final": control(LINEAGE_FILE, NO_RETRY, FINAL_ASSENT),
    "stage-90-days": control(LINEAGE_FILE, CLOSE_LIMIT),
    "close-90-days": control(AUTHORITY_FILE, CLOSE_LIMIT),
    "retry-90-days": control(LINEAGE_FILE, REPEAT_LIMIT),
    "round-90-days": control(LINEAGE_FILE, NO_RETRY),
    "round-last-vote": control(LINEAGE_FILE, LAST_VOTE),
    "citizen-only": control(LINEAGE_FILE, MOTION_SPAM),
    "one-per-proposer": control(LINEAGE_FILE, MOTION_SPAM),
    "kept-slot": control(LINEAGE_FILE, MOTION_SPAM),
    "one-slot": control(LINEAGE_FILE, ONE_SLOT),
    "repeat-keeps-roll": control(AUTHORITY_ROLL_FILE, REPEAT_ROLL),
    "roll-fixed": control(AUTHORITY_ROLL_FILE, MEMBERSHIP_CHANGES, REDRAW),
    "review-cutoff": control(AUTHORITY_ROLL_FILE, TERMINATION),
    "disjoint-assemblies": control(AUTHORITY_ROLL_FILE, SECOND_JURY, JURY_24),
    "assent-no-confirmation": control(AUTHORITY_ROLL_FILE, FINAL_ASSENT),
    "assembly-left": control(AUTHORITY_ROLL_FILE, SECOND_JURY),
    "people-cap": control(BALLOT_FILE, REDRAW),
    "seated-count": control(BALLOT_FILE, REDRAW),
    "draw-order": control(BALLOT_FILE, CLOSED_INVITATIONS),
    "four-jurors": control(BALLOT_FILE, REDRAW),
    "request-lapse": control(BALLOT_FILE, REQUEST_LAPSE, MOTION_SPAM),
    "late-request": control(BALLOT_FILE, REQUEST_LAPSE),
    "acceptance": control(OFFICES_FILE, SIGNED_OFFICE),
    "nominee-exists": control(OFFICES_FILE, NOMINEE_HOLD),
    "nominee-hold": control(BINDINGS_FILE, NOMINEE_HOLD),
    "excluded-hold": control(BINDINGS_FILE, EXCLUSIONS),
    "restore-roll": control(AUTHORITY_ROLL_FILE, ROLL_RESTART, REPRESENTATIVE),
    "restore-assent": control(BALLOT_FILE, REPRESENTATIVE),
    "restore-lapse": control(BALLOT_FILE, REQUEST_LAPSE),
    "restore-one-open": control(TABLES_FILE, TWO_OPEN_RESTART),
    "restore-hold": control((OFFICES_FILE, OFFICE_FILE), NOMINEE_RESTART),
    "receipt-height": control(RESTORE_FILE, RECEIPT_TIP),
    "activation-height": control(RESTORE_FILE, TERMINATION),
    "acceptance-height": control(OFFICE_FILE, ACCEPTANCE),
    "acceptance-time": control(OFFICE_FILE, ACCEPTANCE),
    "one-group": control(BOOK_FILE, PRODUCER_GROUP, PARTIAL_DISCHARGE),
    "one-group-restore": control(RESTORE_FILE, GROUP_RESTART),
    "producer-index": control(RESTORE_FILE, GROUP_RESTART),
    "producer-total": control(BOOK_FILE, PARTIAL_DISCHARGE),
    "reserve-income": control(PAYOUT_FILE, BLOCKED_PROVIDER, ADMIN_REFUND),
    "receiving-limit": control(ASSET_FILE, SUPPLIER_LIMIT, BLOCKED_PROVIDER, CUSTODY_LIMIT, OWED_RESTART),
    "owed-only": control(PAYOUT_FILE, SUPPLIER_LIMIT),
    "advance-must-arrive": control(PAYOUT_FILE, ADVANCE, BLOCKED_ADVANCE),
    "claim-own-credit": control(PAYOUT_FILE, ADMIN_REFUND, BLOCKED_PROVIDER, OWED_RESTART),
    "payee-kept": control(PAYOUT_FILE, BLOCKED_PROVIDER),
    "reserve-stays-live": control(FINANCE_FILE, BLOCKED_PROVIDER),
    "restore-legs": control(JOURNAL_FILE, RESERVED_LEGS, BLOCKED_PROVIDER),
    "restore-credit": control(RESTORE_FILE, OWED_RESTART),
    "late-hearing-funds": control(PETITION_FILE, COMPELLED_HEARING),
    "missed-deadline": control(PETITION_FILE, MISSED_DEADLINE),
    "absent-payee": control(BACKING_FILE, ABSENT_SUBSCRIBER),
    "hearing-deadline": control(PETITION_FILE, UNPUBLISHED),
    "holds-shrink": control(BACKING_FILE, DONOR_MATURITY, PERSONAL_MATURITY),
    "campaign-slot": control(AUTHORITY_FILE, CAMPAIGN_PULSE, RESTORED_PULSE),
    "order-identity": control(ORDER_FILE, ORDER_ID),
    "unanswered-objection": control(LOAN_FILE, OBJECTION),
    "first-window": control(LOAN_FILE, RELEASE_WINDOW),
    "term-blocks": control(ORDER_FILE, MATURITY),
    "bad-correction": control(BOOK_FILE, CORRECTION),
    "plant-class": control(LOAN_FILE, COMMISSIONING, PARTIAL_PLANT),
    "plant-stage": control(LOAN_FILE, COMMISSIONING, PARTIAL_PLANT),
    "plant-inspector": control(LOAN_FILE, COMMISSIONING),
    "plant-late": control(LOAN_FILE, CONSTRUCTION_STOP, VOLUNTARY_ARREARS),
    "plant-evidence": control(LOAN_FILE, COMMISSIONING),
    "plant-early-repay": control(LOAN_FILE, COMMISSIONING, PARTIAL_PLANT, VOLUNTARY_ARREARS),
    "plant-arrears": control(LOAN_FILE, VOLUNTARY_ARREARS, LATER_DRAW),
    "plant-fee": control(LOAN_FILE, CONSTRUCTION_STOP, VOLUNTARY_ARREARS),
    "seal-replaced": control(ORIGIN_FILE, INTAKE),
    "filed-without-seal": control(ORIGIN_FILE, INTAKE),
    "seal-window": control(ORIGIN_FILE, INTAKE),
    "excluded-counted": control(BOOK_FILE, REIMBURSEMENTS),
    "unfiled-after-expiry": control(MANDATE_FILE, REPORTED_COUNTS),
    "filed-within-awards": control(MANDATE_FILE, REPORTED_COUNTS),
    "seal-height": control(MANDATE_FILE, REPORTED_COUNTS),
    "workout-evidence": control(LOAN_FILE, DISTINCT_EVIDENCE),
    "loss-evidence": control(LOAN_FILE, DISTINCT_EVIDENCE),
    "fee-lapse": control(LOAN_FILE, FEE_LAPSE),
    "plant-window": control(ORDER_FILE, PLANT_WINDOW),
    "consents-lapse": control(SETTLEMENT_FILE, CONSENTS_LAPSE, PLEDGE_HELD),
    "pledge-stays": control(SETTLEMENT_FILE, CONSENTS_LAPSE, PLEDGE_HELD),
    "policy-once": control(JOURNAL_FILE, POLICY_ONCE),
    "order-once": control(RESTORE_FILE, ORDER_HISTORY),
    "order-height": control(RESTORE_FILE, ORDER_HISTORY),
    "grant-identity": control(RESTORE_FILE, ORDER_HISTORY),
    "shared-title": control(RESTORE_FILE, ORDER_HISTORY),
    "plant-read": control(READS_FILE, PLANT_READ),
    "plant-award-term": control(PAID_COST_FILE, FEASIBLE_AWARD),
    "lapse-marker": control(LOAN_FILE, RETAINED_LAPSE),
    "review-plant": control(LOAN_FILE, REVIEW_PLANT),
    "review-plant-wait": control(LOAN_FILE, REVIEW_OFFICER),
    "review-plant-role": control(LOAN_FILE, REVIEW_OFFICER),
    "review-terms-role": control(ORDER_FILE, REVIEW_TERMS),
    "review-terms-date": control(ORDER_FILE, REVIEW_TERMS),
    "review-pledge": control(SETTLEMENT_FILE, REVIEW_CANCEL),
    "review-pledge-wait": control(SETTLEMENT_FILE, REVIEW_PLEDGE),
    "review-pledge-finding": control(SETTLEMENT_FILE, REVIEW_PLEDGE),
    "review-pledge-role": control(SETTLEMENT_FILE, REVIEW_PLEDGE),
    "review-fresh": control(LOAN_FILE, REVIEW_FRESH),
    "review-fresh-paid": control(LOAN_FILE, REVIEW_FRESH),
}
CONTROLS = set(CONTROL_RULES)
CONTROL_SOURCES = {p for rule in CONTROL_RULES.values() for p in rule.sources}
INPUTS.update(CONTROL_SOURCES)

# Only these Rust modules can supply a selected test. A few tests intentionally
# assert through shared helpers, listed by exact function below.
FINANCE_DIR = FINANCE_FILE.removesuffix(".rs")
GOV = "crates/iroha_core/src/governance/"
MODEL = "crates/iroha_data_model/src/governance/economics/"
MOTIONS = GOV + "parliament_anonymous/motion_tests.rs"
TOWN = GOV + "parliament_anonymous/motion_tests/town.rs"
DRIVER = GOV + "parliament_anonymous/test_driver.rs"
RESERVED = FINANCE_DIR + "/tests/state_execution/reserved.rs"
VECTORS = FINANCE_DIR + "/tests/vectors.rs"
GUIDANCE_TESTS = FINANCE_DIR + "/tests/vectors/guidance_vectors.rs"
PLANT_TESTS = FINANCE_DIR + "/tests/vectors/guidance_vectors/commissioning.rs"
TEST_MODULES = {
    MOTION: MOTIONS,
    MOTION + "owed::": GOV + "parliament_anonymous/motion_tests/owed.rs",
    AUTHORITY: GOV + "economic_authority/tests.rs",
    PARTICIPATION: GOV + "economic_participation/tests.rs",
    PARTICIPATION + "deadline::": GOV + "economic_participation/tests/deadline.rs",
    PARTICIPATION + "maturity::": GOV + "economic_participation/tests/maturity.rs",
    ROLL: MODEL + "roll/tests.rs",
    "governance::economics::reads::mandate::tests::": MANDATE_FILE,
    "governance::economics::reads::tests::": READS_FILE,
    "governance::economics::guidance::settlement::tests::": MODEL + "guidance/settlement/tests.rs",
    "governance::economics::guidance::paid_cost::tests::": MODEL + "guidance/paid_cost/tests.rs",
    FINANCE + "origin::tests::": ORIGIN_FILE,
    FINANCE + "restore::tests::": RESTORE_FILE,
    FINANCE + "payout::tests::": PAYOUT_FILE,
    FINANCE_TESTS: FINANCE_DIR + "/tests.rs",
    FINANCE_TESTS + "loan_tests::": FINANCE_DIR + "/loan_tests.rs",
    FINANCE_TESTS + "civic_replay::": FINANCE_DIR + "/tests/civic_replay.rs",
    AVAILABILITY: FINANCE_DIR + "/tests/reimbursement/availability.rs",
    EXECUTION: FINANCE_DIR + "/tests/state_execution.rs",
    EXECUTION + "office::": FINANCE_DIR + "/tests/state_execution/office.rs",
    EXECUTION + "reserved::": RESERVED,
    EXECUTION + "reserved::advance::": FINANCE_DIR + "/tests/state_execution/reserved/advance.rs",
    EXECUTION + "reserved::plant::": FINANCE_DIR + "/tests/state_execution/reserved/plant.rs",
    "smartcontracts::isi::asset::isi::quantity_authorization::tests::":
        "crates/iroha_core/src/smartcontracts/isi/asset/quantity_authorization.rs",
    GUIDANCE: GUIDANCE_TESTS,
    PLANT: PLANT_TESTS,
}
TEST_SOURCES = set(TEST_MODULES.values()) | {TOWN, DRIVER, VECTORS}
INPUTS.update(TEST_SOURCES)
SELECTED_TESTS = REGRESSIONS | {name for spec in CONTROL_RULES.values() for name in spec.tests}


class FailureSite(NamedTuple):
    """An exact source fragment. @ marks the one-based panic location in the instrumented file."""

    test: str
    expression: str
    helper: tuple[str, str] | None = None


def refused(test):
    return FailureSite(test, 'result.@expect_err("the step is refused")', (MOTIONS, "refusal"))


# The disabled rule selects the permitted panic expressions, even where the
# same Rust test exercises several controls. Every reported failure must match.
# Adjacent lines disambiguate statements repeated inside a single function.
FAILURE_SITES = {
    "review-plant": (
        FailureSite(REVIEW_PLANT, "let approved = l.step(id, 4, when, cert.clone()).@unwrap();"),
    ),
    "review-plant-wait": (
        FailureSite(REVIEW_OFFICER, "@assert_eq!(l.step(id, 4, review, cert.clone()), Err(R::Pending));"),
    ),
    "review-plant-role": (
        FailureSite(REVIEW_OFFICER, "@assert_eq!(l.step(id, who, day, cert.clone()), Err(R::Unauthorized));"),
    ),
    "review-terms-role": (
        FailureSite(REVIEW_TERMS, "@assert_eq!(l.step(id, 6, 11, ActionV1::Apply(role)), Err(R::Evidence));"),
    ),
    "review-terms-date": (
        FailureSite(REVIEW_TERMS, "@assert_eq!(l.step(id, 6, 11, ActionV1::Apply(date)), Err(R::Evidence));"),
    ),
    "review-pledge": (
        FailureSite(REVIEW_CANCEL, "l.step(id, 4, day, cancel).@unwrap();"),
    ),
    "review-pledge-wait": (
        FailureSite(REVIEW_PLEDGE, "@assert_eq!(l.step(id, 4, review, dated.clone()), Err(R::Pending));"),
    ),
    "review-pledge-finding": (
        FailureSite(REVIEW_PLEDGE, "@assert_eq!(l.step(id, 4, day, dated), Err(R::Pending));"),
    ),
    "review-pledge-role": (
        FailureSite(REVIEW_PLEDGE, "@assert_eq!(l.step(id, who, day, cancel.clone()), Err(R::Unauthorized));"),
    ),
    "review-fresh": (
        FailureSite(REVIEW_FRESH, "@assert_eq!(l.step(id, 4, day, cancel), Err(R::Evidence));"),
    ),
    "review-fresh-paid": (
        FailureSite(REVIEW_FRESH, "@assert_eq!(l.step(id, 4, day, compensation), Err(R::Evidence));"),
    ),
    "smallest-roll": (refused(ROLL_TOO_SMALL),),
    "jury-target": (FailureSite(SMALL_TARGETS, "let error = roll.fit_assembly(&mut policy).@unwrap_err();"),),
    "one-third": (
        FailureSite(JURY_CAP,
            "@assert_eq!(\n"
            "                    roll.fit_assembly(&mut policy),\n"
            "                    Err(RollErrorV1::BodyLimit {\n"
            "                        limit,\n"
            "                        people: third\n"
            "                    })\n"
            "                );"),
        FailureSite(JURY_24, "@assert_eq!(town.seats(id, JURY), jury);", (MOTIONS, "carries_at")),
        FailureSite(JURY_30, "@assert_eq!(town.seats(id, JURY), jury);", (MOTIONS, "carries_at")),
    ),
    "seat-window": (
        FailureSite(ALL_SEATS, "@assert_eq!(policy.lifecycle_policy.invitation_window_ms, 604_800_000);"),
        FailureSite(SEAT_WEEK,
            "@assert_eq!(\n"
            "        town.attempt(vote)\n"
            "            .policy()\n"
            "            .lifecycle_policy\n"
            "            .invitation_window_ms,\n"
            "        SEAT_WINDOW_MS_V1\n"
            "    );"),
    ),
    "two-thirds-left": (refused(ROLL_LEFT),),
    "representative": (refused(REPRESENTATIVE),),
    "whole-roll": (refused(ROLL_QUORUM),),
    "no-is-final": (refused(NO_RETRY), refused(FINAL_ASSENT),),
    "stage-90-days": (refused(CLOSE_LIMIT),),
    "close-90-days": (refused(CLOSE_LIMIT),),
    "retry-90-days": (refused(REPEAT_LIMIT),),
    "round-90-days": (refused(NO_RETRY),),
    "round-last-vote": (refused(LAST_VOTE),),
    "citizen-only": (refused(MOTION_SPAM),),
    "one-per-proposer": (refused(MOTION_SPAM),),
    "kept-slot": (refused(MOTION_SPAM),),
    "one-slot": (
        FailureSite(ONE_SLOT, 'let id = self.open(proposal, 0).@expect("open the stage");', (TOWN, "carry")),
    ),
    "repeat-keeps-roll": (FailureSite(REPEAT_ROLL, "@assert!(invited.is_subset(&roll));"),),
    "roll-fixed": (
        FailureSite(MEMBERSHIP_CHANGES,
            'self.enact(id).@expect("the approved stage takes effect");', (TOWN, "carry")),
        FailureSite(REDRAW, "@assert_eq!(self.restore(), Ok(()));", (TOWN, "restart")),
    ),
    "review-cutoff": (
        FailureSite(TERMINATION,
            "@assert_eq!(\n"
            "        candidates(&town, first),\n"
            "        everyone[1..].iter().cloned().collect()\n"
            "    );"),
    ),
    "disjoint-assemblies": (
        FailureSite(JURY_24, 'town.enact(id).@expect("the assembly approves");', (MOTIONS, "carries_at")),
        refused(SECOND_JURY),
    ),
    "assent-no-confirmation": (FailureSite(FINAL_ASSENT, "@assert!(confirmation.is_empty());"),),
    "assembly-left": (refused(SECOND_JURY),),
    "people-cap": (
        FailureSite(REDRAW,
            "@assert!(\n"
            "        before.is_subset(&people) && people.len() <= 10,\n"
            '        "{}",\n'
            "        people.len()\n"
            "    );"),
    ),
    "seated-count": (
        FailureSite(REDRAW,
            "@assert!(\n"
            "        before.is_subset(&people) && people.len() <= 10,\n"
            '        "{}",\n'
            "        people.len()\n"
            "    );"),
    ),
    "draw-order": (refused(CLOSED_INVITATIONS),),
    "four-jurors": (
        FailureSite(REDRAW,
            "@assert!(\n"
            "        town.attempt(first).body(JURY).is_none(),\n"
            '        "three jurors are too few"\n'
            "    );"),
    ),
    "request-lapse": (
        refused(REQUEST_LAPSE),
        FailureSite(MOTION_SPAM, '.@expect("a live lifecycle item");', (DRIVER, "step")),
    ),
    "late-request": (refused(REQUEST_LAPSE),),
    "acceptance": (refused(SIGNED_OFFICE),),
    "nominee-exists": (refused(NOMINEE_HOLD),),
    "nominee-hold": (refused(NOMINEE_HOLD),),
    "excluded-hold": (refused(EXCLUSIONS),),
    "restore-roll": (refused(ROLL_RESTART),),
    "restore-assent": (refused(REPRESENTATIVE),),
    "restore-lapse": (
        FailureSite(REQUEST_LAPSE,
            "@assert!(\n"
            "            town.restart_with(first, |attempt| attempt.lapse_for_test(change))\n"
            "                .is_err()\n"
            "        );"),
    ),
    "restore-one-open": (refused(TWO_OPEN_RESTART),),
    "restore-hold": (FailureSite(NOMINEE_RESTART, "@assert!(write(name.clone(), changed).is_err());"),),
    "receipt-height": (FailureSite(RECEIPT_TIP, "@assert_eq!(receipt_at(&frame, 49), Err(R::Evidence));"),),
    "activation-height": (
        FailureSite(TERMINATION,
            "@assert!(\n"
            "        crate::smartcontracts::isi::producer_finance::validate_restore(\n"
            "            town.state.view().world(),\n"
            "            &super::test_driver::network(),\n"
            "            town.height - 1,\n"
            "            Some(town.now_ms),\n"
            "        )\n"
            "        .is_err()\n"
            "    );"),
    ),
    "acceptance-height": (
        FailureSite(ACCEPTANCE,
            "@assert_eq!(\n"
            "            office::restore_acceptances(\n"
            "                state.view().world(),\n"
            "                10,\n"
            "                Some(11_000),\n"
            "                &mut BTreeSet::new()\n"
            "            ),\n"
            "            Err(R::Evidence)\n"
            "        );"),
    ),
    "acceptance-time": (
        FailureSite(ACCEPTANCE,
            "@assert_eq!(\n"
            "                office::restore_acceptances(state.view().world(), 11, tip, &mut BTreeSet::new()),\n"
            "                Err(R::Evidence)\n"
            "            );"),
    ),
    "one-group": (
        FailureSite(PRODUCER_GROUP,
            "@assert_eq!(book.reserve(&m, &next, 500, 20), Err(R::Limit));\n"
            "    assert_eq!(book, before);\n"
            "    // A second producer in an independent group can use the remaining room."),
        FailureSite(PARTIAL_DISCHARGE,
            "@assert_eq!(book.check_award(&relabelled, 20, stake), Err(R::Limit));"),
    ),
    "one-group-restore": (
        FailureSite(GROUP_RESTART, "@assert_eq!(rebuilt.include(&other, &p.original), Err(R::Evidence));"),
    ),
    "producer-index": (FailureSite(GROUP_RESTART, "@assert_eq!(rebuilt.check(&p.b), Err(R::Evidence));"),),
    "producer-total": (FailureSite(PARTIAL_DISCHARGE, "@assert_eq!(book.validate(), Err(R::Evidence));"),),
    "reserve-income": (
        FailureSite(ADMIN_REFUND, "dispatch(&state, h, &actor(12), &close).@unwrap();"),
        FailureSite(BLOCKED_PROVIDER, "dispatch(&state, height, &payer, &partial).@unwrap();"),
    ),
    "receiving-limit": (
        FailureSite(CUSTODY_LIMIT,
            "@assert_eq!(\n"
            "            authorization.control_policy,\n"
            "            NumericAssetTransferControlPolicy::Enforce\n"
            "        );"),
        FailureSite(OWED_RESTART, "@assert!(pay(&mut town, |tx| claim().execute(signer, tx)).is_err());"),
    ),
    "owed-only": (
        FailureSite(SUPPLIER_LIMIT, "@assert!(dispatch(&state, height, &signer, &release).is_err());"),
    ),
    "advance-must-arrive": (
        FailureSite(ADVANCE, '|_| @panic!("no claim can replace the advance"),'),
        FailureSite(BLOCKED_ADVANCE,
            "@assert!(matches!(\n"
            "        dispatch(&state, t.slot, &wallet, &op),\n"
            "        Err(Error::AssetTransferAdmission(\n"
            "            AssetTransferAdmissionError::HoldingLimitExceeded(_)\n"
            "        ))\n"
            "    ));"),
    ),
    "claim-own-credit": (
        FailureSite(BLOCKED_PROVIDER,
            "@assert_eq!(dispatch(state, h, &actor(who), &op), Err(refusal(reason)));", (RESERVED, "claim_after_sunset")),
        FailureSite(ADMIN_REFUND, "@assert_eq!(claimable(view.world(), m.facility, &m.manager), Ok(0));"),
        FailureSite(OWED_RESTART, "@assert!(pay(&mut town, |tx| claim().execute(signer, tx)).is_err());"),
    ),
    "payee-kept": (FailureSite(BLOCKED_PROVIDER, "dispatch(&state, 61, &payer, &finish).@unwrap();"),),
    "reserve-stays-live": (
        FailureSite(BLOCKED_PROVIDER,
            "@assert_eq!(has_live(&tx.world), remaining != 0);", (RESERVED, "check_provider")),
    ),
    "restore-legs": (
        FailureSite(RESERVED_LEGS,
            "@assert!(\n"
            "                replay\n"
            "                    .verify(&view, &network, &m, &forged, &actual.receipt)\n"
            "                    .is_err()\n"
            "            );"),
        FailureSite(BLOCKED_PROVIDER,
            "@assert!(\n"
            "                        replay\n"
            "                            .verify(world, state.network_id_ref(), m, &tampered, &result)\n"
            "                            .is_err()\n"
            "                    );", (RESERVED, "replay_prefix")),
    ),
    "restore-credit": (
        FailureSite(OWED_RESTART, "@assert!(restored_with(&mut town, name, wrong).is_err());"),
    ),
    "late-hearing-funds": (
        FailureSite(COMPELLED_HEARING, "@assert_eq!(step(&input, &tx.world), expected);"),
    ),
    "missed-deadline": (FailureSite(MISSED_DEADLINE, "s.apply(&account(5), 14, remedy.clone()).@unwrap();"),),
    "absent-payee": (
        FailureSite(ABSENT_SUBSCRIBER,
            ".apply(&account(90), 750, Act::ReturnSubscription(donor.clone()))\n"
            "        .@unwrap();"),
    ),
    "hearing-deadline": (
        FailureSite(UNPUBLISHED,
            ".apply(&account(90), 2_000, petition(case, Step::Lapse))\n"
            "        .@unwrap();"),
    ),
    "holds-shrink": (
        FailureSite(PERSONAL_MATURITY,
            "s.apply(&account(90), 753, Act::ReturnSubscription(account(11)))\n"
            "        .@unwrap();"),
        FailureSite(DONOR_MATURITY,
            "@assert_eq!(\n"
            "        replay.replay_verified(&network(), 750, &forged),\n"
            "        Err(Error::Evidence)\n"
            "    );"),
    ),
    "campaign-slot": (
        FailureSite(RESTORED_PULSE,
            "@assert!(matches!(\n"
            "        check_frozen_campaign(&mandate, grant, &other),\n"
            '        Err(ExecutionAttemptError::Rejected(e)) if e == invalid("InvalidTerms")\n'
            "    ));"),
    ),
    "order-identity": (
        FailureSite(ORDER_ID,
            "@assert_eq!(\n"
            "        Loan::open(taken.clone(), &m, &actor(17), 10),\n"
            "        Err(R::Evidence)\n"
            "    );"),
    ),
    "unanswered-objection": (FailureSite(OBJECTION, "p.step(55, 81, Expire).@unwrap(),"),),
    "first-window": (FailureSite(RELEASE_WINDOW, "@assert_eq!(loan.step(1, 42, Start), Err(R::Expired));"),),
    "term-blocks": (FailureSite(MATURITY, "@assert_eq!(c.validate(&m), Err(R::InvalidTerms));"),),
    "bad-correction": (FailureSite(CORRECTION, "p.b.observe(x, 19).@unwrap();"),),
    "plant-class": (
        FailureSite(COMMISSIONING,
            "@assert_eq!(\n"
            "        restored.status(m.facility, c.due).unwrap().stage,\n"
            "        StageV1::Commissioning\n"
            "    );"),
        FailureSite(PARTIAL_PLANT, "@assert_eq!(l.step(id, 6, 31, ActionV1::Repay(1)), Err(R::Pending));"),
    ),
    "plant-stage": (
        FailureSite(COMMISSIONING,
            "@assert_eq!(\n"
            "        restored.status(m.facility, c.due).unwrap().stage,\n"
            "        StageV1::Commissioning\n"
            "    );"),
        FailureSite(PARTIAL_PLANT, "@assert_eq!(l.replay.loans[&id].stage, StageV1::Commissioning);"),
    ),
    "plant-inspector": (
        FailureSite(COMMISSIONING, "@assert_eq!(l.step(id, 1, 33, cert.clone()), Err(R::Unauthorized));"),
    ),
    "plant-late": (
        FailureSite(CONSTRUCTION_STOP,
            "@assert_eq!(\n"
            "        l.step(id, 9, overdue, ActionV1::Commission([79; 32])),\n"
            "        Err(R::Expired)\n"
            "    );"),
        FailureSite(VOLUNTARY_ARREARS,
            "@assert_eq!(\n"
            "        l.step(id, 9, day, ActionV1::Commission([79; 32])),\n"
            "        Err(R::Expired)\n"
            "    );"),
    ),
    "plant-evidence": (
        FailureSite(COMMISSIONING,
            "@assert_eq!(\n"
            "            l.step(id, 9, 33, ActionV1::Commission(stale)),\n"
            "            Err(R::Evidence)\n"
            "        );"),
    ),
    "plant-early-repay": (
        FailureSite(COMMISSIONING, "@assert_eq!(l.step(id, 6, 33, ActionV1::Repay(1)), Err(R::Pending));"),
        FailureSite(PARTIAL_PLANT, "@assert_eq!(l.step(id, 6, 31, ActionV1::Repay(1)), Err(R::Pending));"),
        FailureSite(VOLUNTARY_ARREARS,
            "@assert_eq!(l.step(id, 6, c.due, ActionV1::Repay(50)), Err(R::Pending));"),
    ),
    "plant-arrears": (
        FailureSite(VOLUNTARY_ARREARS,
            "@assert_eq!(l.step(id, 6, day, ActionV1::Repay(51)), Err(R::Limit));"),
        FailureSite(LATER_DRAW, "l.step(id, 6, day, ActionV1::Repay(payment)).@unwrap();"),
    ),
    "plant-fee": (
        FailureSite(CONSTRUCTION_STOP, "@assert_eq!(l.replay.loans[&id].stage, StageV1::Closed);"),
        FailureSite(VOLUNTARY_ARREARS, "@assert_eq!(l.replay.loans[&id].stage, StageV1::Closed);"),
    ),
    "seal-replaced": (
        FailureSite(INTAKE, "@assert_eq!(seal(row.clone(), &m, id, clearing), Err(R::Evidence));"),
    ),
    "filed-without-seal": (FailureSite(INTAKE, "@assert_eq!(bound(&missing, &m, id), Err(R::Evidence));"),),
    "seal-window": (
        FailureSite(INTAKE,
            "@assert_eq!(attempt(&m, clearing), Err(R::Evidence));\n"
            "        m.rules.priority = [43; 32];"),
    ),
    "excluded-counted": (
        FailureSite(REIMBURSEMENTS,
            "@assert_eq!(\n"
            "        stored.clearing,\n"
            "        Some(reads::ClearingOutcomesV1 {\n"
            "            sealed_at: 11,\n"
            "            expires_at: 30,\n"
            "            zero_fill: 1,\n"
            "            positive: 2,\n"
            "        })\n"
            "    );", (GUIDANCE_TESTS, "partial_awards_after_handoff")),
    ),
    "unfiled-after-expiry": (
        FailureSite(REPORTED_COUNTS, "@assert_eq!(decoded.unfiled_at_expiry(), expected);"),
    ),
    "filed-within-awards": (
        FailureSite(REPORTED_COUNTS, "@assert_eq!(project(30, row.clone()), Err(RefusalV1::Evidence));"),
    ),
    "seal-height": (
        FailureSite(REPORTED_COUNTS, "@assert_eq!(project(10, row.clone()), Err(RefusalV1::Evidence));"),
    ),
    "workout-evidence": (
        FailureSite(DISTINCT_EVIDENCE,
            "@assert_eq!(\n"
            "        l.step(id, 1, day, ActionV1::Workout(certificate)),\n"
            "        Err(R::Evidence)\n"
            "    );"),
    ),
    "loss-evidence": (
        FailureSite(DISTINCT_EVIDENCE, "@assert_eq!(l.step(id, 3, day, assess(invalid)), Err(R::Evidence));"),
    ),
    "fee-lapse": (FailureSite(FEE_LAPSE, "l.step(id, 18, 33, ActionV1::Expire).@unwrap();"),),
    "plant-window": (
        FailureSite(PLANT_WINDOW,
            "@assert_eq!(\n"
            "            l.step(c.order, 6, 11, ActionV1::Apply(c.clone())),\n"
            "            Err(R::InvalidTerms)\n"
            "        );"),
    ),
    "consents-lapse": (
        FailureSite(CONSENTS_LAPSE, "l.step(id, 6, day, ActionV1::Expire).@unwrap();"),
        FailureSite(PLEDGE_HELD, "@assert!(b.consents_only());"),
    ),
    "pledge-stays": (
        FailureSite(CONSENTS_LAPSE, "@assert_eq!(l.step(id, 6, day, ActionV1::Expire), Err(R::Pending));"),
        FailureSite(PLEDGE_HELD, "@assert!(!b.consents_only());\n    apply(&mut b, CUSTODIAN, Cancel);"),
    ),
    "policy-once": (
        FailureSite(POLICY_ONCE,
            "@assert_eq!(\n"
            "        verify(&mut replay, 15, 3, ActionV1::SealClearing(awards)),\n"
            "        Err(R::Duplicate)\n"
            "    );"),
    ),
    "order-once": (
        FailureSite(ORDER_HISTORY,
            "@assert_eq!(\n"
            "            restore::check_availability(&*tx.world, &grants, count, &mut seen),\n"
            "            Err(R::Evidence)\n"
            "        );"),
    ),
    "order-height": (
        FailureSite(ORDER_HISTORY,
            "@assert_eq!(\n"
            "                restore::check_availability(&*tx.world, &grants, count, &mut seen.clone()),\n"
            "                Err(R::Evidence)\n"
            "            );"),
    ),
    "grant-identity": (
        FailureSite(ORDER_HISTORY,
            "@assert_eq!(\n"
            "            restore::check_availability(world, &grants, count, &mut seen.clone()),\n"
            "            Err(R::Duplicate)\n"
            "        );"),
    ),
    "shared-title": (
        FailureSite(ORDER_HISTORY,
            "@assert_eq!(\n"
            "            restore::check_availability(&*tx.world, &grants, count, &mut seen.clone()),\n"
            "            Err(R::Conflict)\n"
            "        );"),
    ),
    "plant-read": (
        FailureSite(PLANT_READ, "@assert_eq!(observe(89, Some(impossible)), Err(RefusalV1::Evidence));"),
    ),
    "plant-award-term": (FailureSite(FEASIBLE_AWARD, "@assert_eq!(result, Err(RefusalV1::InvalidTerms));"),),
    "lapse-marker": (
        FailureSite(RETAINED_LAPSE,
            "@assert_eq!(retained.validate(&m), Err(R::Evidence));\n"
            "            retained.fee_lapsed_at = Some(c.due);"),
    ),
}

# Reviewed disabled-rule descriptions. @name@ denotes the named test-only
# selector. Whitespace in each replacement and all bytes outside it are significant.
REVIEWED_CHANGES = {
    ROLL_FILE: (
        ("/// The smallest jury that one absent person cannot stop.",
         "/// Reverse check only.\n#[must_use]\npub fn off(rule: &str) -> bool {\n    "
         "std::env::var(\"RULE_OFF\").is_ok_and(|name| name == rule)\n}\n\n/// The smallest jury that one "
         "absent person cannot stop."),
        ("if size < SMALLEST_ROLL_V1 {",
         "if size < SMALLEST_ROLL_V1 && !@smallest-roll@ {"),
        ("policy.lifecycle_policy.invitation_window_ms = SEAT_WINDOW_MS_V1;",
         "if !@seat-window@ {\n            policy.lifecycle_policy.invitation_window_ms = "
         "SEAT_WINDOW_MS_V1;\n        }"),
        ("if present < usize::from(needed) {\n            return Err(RollErrorV1::TooFewLeft { "
         "present, needed });\n        }\n        if present > eligible ||",
         "if present < usize::from(needed) && !@two-thirds-left@ {\n            return "
         "Err(RollErrorV1::TooFewLeft { present, needed });\n        }\n        if !@representative@ "
         "&& present > eligible || !@representative@ &&"),
        ("if target < ROBUST_JURY_SEATS_V1 {",
         "if target < ROBUST_JURY_SEATS_V1 && !@jury-target@ {"),
        ("let most = self.assembly_people();",
         "let most = if @one-third@ { self.0 / 2 } else { self.assembly_people() };"),
    ),
    LINEAGE_FILE: (
        ("match attempt.attempt().status {\n        // Its ballots",
         "if iroha_data_model::governance::economics::roll::@no-is-final@ {\n        return "
         "Ok(attempt.is_terminal());\n    }\n    match attempt.attempt().status {\n        // Its "
         "ballots"),
        ("if created_ms > window_end(first_ms)? {",
         "if created_ms > window_end(first_ms)? && "
         "!iroha_data_model::governance::economics::roll::@stage-90-days@ {"),
        ("if created_ms >= window_end(before_ms)? {",
         "if created_ms >= window_end(before_ms)? && "
         "!iroha_data_model::governance::economics::roll::@retry-90-days@ {"),
        ("if created_ms < window_end(last_ms)? {",
         "if created_ms < window_end(last_ms)? && "
         "!iroha_data_model::governance::economics::roll::@round-90-days@ {"),
        ("proposal.stage = match (proposal.stage, passed) {",
         "if iroha_data_model::governance::economics::roll::@round-last-vote@ {\n            return "
         "Ok(last);\n        }\n        proposal.stage = match (proposal.stage, passed) {"),
        ("if eligible.binary_search(proposer).is_err() {",
         "if eligible.binary_search(proposer).is_err() && "
         "!iroha_data_model::governance::economics::roll::@citizen-only@ {"),
        ("if world.parliament_anonymous_due().iter().any(|(id, _)| {",
         "if !iroha_data_model::governance::economics::roll::@one-per-proposer@ && "
         "world.parliament_anonymous_due().iter().any(|(id, _)| {"),
        ("limit.saturating_sub(1).max(1)",
         "if iroha_data_model::governance::economics::roll::@kept-slot@ { limit } else if "
         "iroha_data_model::governance::economics::roll::@one-slot@ { limit.saturating_sub(1) } else "
         "{ limit.saturating_sub(1).max(1) }"),
    ),
    AUTHORITY_ROLL_FILE: (
        ("for earlier in 0..sequence {",
         "for earlier in 0..if iroha_data_model::governance::economics::roll::@repeat-keeps-roll@ { "
         "0 } else { sequence } {"),
        ("Some(roll) => eligible.retain(|account| roll.binary_search(account).is_ok()),",
         "Some(roll) => eligible.retain(|account| "
         "iroha_data_model::governance::economics::roll::@roll-fixed@ || "
         "roll.binary_search(account).is_ok()),"),
        (".is_some_and(|bond| bond.bonded_height < started)",
         ".is_some_and(|bond| iroha_data_model::governance::economics::roll::@review-cutoff@ || "
         "bond.bonded_height < started)"),
        ("let seated = if matches!(proposal.stage, EconomicStageV1::SecondAssembly(_)) {",
         "let seated = if !iroha_data_model::governance::economics::roll::@disjoint-assemblies@ && "
         "matches!(proposal.stage, EconomicStageV1::SecondAssembly(_)) {"),
        ("roll.binary_search(account).is_ok() && !seated.contains(account)",
         "(iroha_data_model::governance::economics::roll::@roll-fixed@ || "
         "roll.binary_search(account).is_ok()) && !seated.contains(account)"),
        ("Some(proposal) if matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)) => {",
         "Some(proposal) if !iroha_data_model::governance::economics::roll::@assent-no-confirmation@ "
         "&& matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)) => {"),
        ("if present < usize::from(needed) {",
         "if present < usize::from(needed) && "
         "!iroha_data_model::governance::economics::roll::@assembly-left@ {"),
        ("proposal: &EconomicProposalV1,\n) -> Checked<()> {",
         "proposal: &EconomicProposalV1,\n) -> Checked<()> {\n    if "
         "iroha_data_model::governance::economics::roll::@restore-roll@ {\n        return Ok(());\n    "
         "}"),
        (".map(|roll| u32::from(roll.two_thirds()))",
         ".map(|roll| if iroha_data_model::governance::economics::roll::@whole-roll@ { 3 } else { "
         "u32::from(roll.two_thirds()) })"),
    ),
    OFFICES_FILE: (
        ("if missing.is_empty() {\n        Ok(named)",
         "if missing.is_empty() || iroha_data_model::governance::economics::roll::@acceptance@ {\n    "
         "    Ok(named)"),
        ("if missing.is_empty() {\n        Ok(())",
         "if missing.is_empty() || iroha_data_model::governance::economics::roll::@nominee-exists@ "
         "{\n        Ok(())"),
        (".is_none_or(|kept| kept < until)",
         ".is_none_or(|kept| kept < until && "
         "!iroha_data_model::governance::economics::roll::@restore-hold@) && "
         "!iroha_data_model::governance::economics::roll::@restore-hold@"),
    ),
    AUTHORITY_FILE: (
        ("if closure.closing_ms > end {",
         "if closure.closing_ms > end && "
         "!iroha_data_model::governance::economics::roll::@close-90-days@ {"),
        (") != Some(terms.slot)\n    {",
         ") != Some(terms.slot)\n        && "
         "!iroha_data_model::governance::economics::roll::@campaign-slot@\n    {"),
    ),
    BALLOT_FILE: (
        ("if self.economic_proposal().is_none() || self.qualification.ended.is_none() {",
         "if self.economic_proposal().is_none() || self.qualification.ended.is_none() || "
         "iroha_data_model::governance::economics::roll::@request-lapse@ {"),
        ("Some((body, due_ms)) if now_ms >= due_ms => Err(Error::RequestWindowClosed { body }),",
         "Some((body, due_ms)) if now_ms >= due_ms && "
         "!iroha_data_model::governance::economics::roll::@late-request@ => "
         "Err(Error::RequestWindowClosed { body }),"),
        ("if !self.is_constitutional_assembly() {\n            return "
         "Ok(Cow::Borrowed(&generation.candidates));",
         "if !self.is_constitutional_assembly() || "
         "iroha_data_model::governance::economics::roll::@people-cap@ {\n            return "
         "Ok(Cow::Borrowed(&generation.candidates));"),
        ("let open = people.saturating_sub(seated.len());",
         "let open = if iroha_data_model::governance::economics::roll::@seated-count@ { people } "
         "else { people.saturating_sub(seated.len()) };"),
        ("if self.is_constitutional_assembly() && open {",
         "if self.is_constitutional_assembly() && open && "
         "!iroha_data_model::governance::economics::roll::@draw-order@ {"),
        ("pub(super) fn validate_restored_assent(&self) -> Result<(), Error> {",
         "pub(super) fn validate_restored_assent(&self) -> Result<(), Error> {\n        if "
         "iroha_data_model::governance::economics::roll::@restore-assent@ {\n            return "
         "Ok(());\n        }"),
        ("usize::from(if self.is_constitutional_assembly() {",
         "usize::from(if self.is_constitutional_assembly() && "
         "!iroha_data_model::governance::economics::roll::@four-jurors@ {"),
        ("Some((body, due_ms)) if body == lapse.body && lapse.at.timestamp_ms >= due_ms =>",
         "_ if iroha_data_model::governance::economics::roll::@restore-lapse@ => Ok(()),\n            "
         "Some((body, due_ms)) if body == lapse.body && lapse.at.timestamp_ms >= due_ms =>"),
    ),
    TABLES_FILE: (
        ("if !attempt.is_terminal() && !proposers.insert(&proposal.motion.proposer) {",
         "if !attempt.is_terminal() && !proposers.insert(&proposal.motion.proposer) && "
         "!iroha_data_model::governance::economics::roll::@restore-one-open@ {"),
    ),
    BINDINGS_FILE: (
        ("|| office::keeps_nominee(&state.world, account, state.block_unix_timestamp_ms())",
         "|| !iroha_data_model::governance::economics::roll::@nominee-hold@ && "
         "office::keeps_nominee(&state.world, account, state.block_unix_timestamp_ms())"),
        ("if p.motion.recusals.binary_search(account).is_ok()",
         "if (if iroha_data_model::governance::economics::roll::@excluded-hold@ { p.motion.proposer "
         "== *account } else { p.motion.recusals.binary_search(account).is_ok() })"),
    ),
    OFFICE_FILE: (
        ("restore::indexed(world, name.clone(), until, seen)?;",
         "if iroha_data_model::governance::economics::roll::@restore-hold@ { "
         "seen.insert(name.clone()); continue; }\n        restore::indexed(world, name.clone(), "
         "until, seen)?;"),
        ("let until = expected.get(name).ok_or(R::Evidence)?;",
         "let until = expected.get(name).or_else(|| "
         "iroha_data_model::governance::economics::roll::@restore-hold@.then_some(&0)).ok_or(R::Evidence)?;"),
        ("|| !(1..=height).contains(&row.height)",
         "|| !(1..=height).contains(&row.height) && "
         "!iroha_data_model::governance::economics::roll::@acceptance-height@"),
        ("|| tip_ms.is_none_or(|tip| row.timestamp_ms > tip)",
         "|| tip_ms.is_none_or(|tip| row.timestamp_ms > tip) && "
         "!iroha_data_model::governance::economics::roll::@acceptance-time@"),
    ),
    RESTORE_FILE: (
        ("if !(1..=height).contains(&receipt.height) {",
         "if !(1..=height).contains(&receipt.height) && "
         "!iroha_data_model::governance::economics::roll::@receipt-height@ {"),
        ("if !(1..=height).contains(&auth.activated_at) {",
         "if !(1..=height).contains(&auth.activated_at) && "
         "!iroha_data_model::governance::economics::roll::@activation-height@ {"),
        ("if *group != loan.c.cluster {",
         "if *group != loan.c.cluster && "
         "!iroha_data_model::governance::economics::roll::@one-group-restore@ {"),
        ("if self.producers != b.producers",
         "if self.producers != b.producers && "
         "!iroha_data_model::governance::economics::roll::@producer-index@"),
        ("indexed(world, key(\"payout\", id), &row, seen)?;",
         "if iroha_data_model::governance::economics::roll::@restore-credit@ {\n            "
         "seen.insert(key(\"payout\", id));\n        } else {\n            indexed(world, key(\"payout\", "
         "id), &row, seen)?;\n        }"),
        ("if local <= *last || !seen.contains(&name)",
         "if local <= *last && !iroha_data_model::governance::economics::roll::@order-once@ || "
         "!seen.contains(&name)"),
        ("if r.height < height\n            || op.facility != facility",
         "if r.height < height && !iroha_data_model::governance::economics::roll::@order-height@\n    "
         "        || op.facility != facility"),
        ("|| grants.get(&row.order).is_some_and(|&at| at <= height)",
         "|| grants.get(&row.order).is_some_and(|&at| at <= height && "
         "!iroha_data_model::governance::economics::roll::@grant-identity@)"),
        ("if titles.contains_key(&row.receipt) {",
         "if titles.contains_key(&row.receipt) && "
         "!iroha_data_model::governance::economics::roll::@shared-title@ {"),
    ),
    BOOK_FILE: (
        (".is_some_and(|(group, _)| *group != c.cluster)",
         ".is_some_and(|(group, _)| *group != c.cluster && "
         "!iroha_data_model::governance::economics::roll::@one-group@)"),
        ("if by_cluster != self.clusters {",
         "if by_cluster != self.clusters && "
         "!iroha_data_model::governance::economics::roll::@producer-total@ {"),
        ("policy\n                .quota(\n                    period,\n                    height,\n    "
         "                self.prior_brakes,\n                    self.prior_reserves.as_ref(),\n      "
         "              Some(&x),\n                )\n                .ok()",
         "let assessed = policy.quota(\n                period,\n                height,\n              "
         "  self.prior_brakes,\n                self.prior_reserves.as_ref(),\n                "
         "Some(&x),\n            );\n            if "
         "iroha_data_model::governance::economics::roll::@bad-correction@ {\n                "
         "Some(assessed?)\n            } else {\n                assessed.ok()\n            }"),
        ("zero_fill: u64::try_from(seal.fills.len() - positive).map_err(|_| R::Overflow)?,",
         "zero_fill: if iroha_data_model::governance::economics::roll::@excluded-counted@ { 0 } else "
         "{ u64::try_from(seal.fills.len() - positive).map_err(|_| R::Overflow)? },"),
    ),
    PAYOUT_FILE: (
        ("let row = self.balance(signer, &read)?;",
         "let row = self.balance(signer, &read)?;\n            if "
         "iroha_data_model::governance::economics::roll::@claim-own-credit@ {\n                "
         "book.totals.reserved_payouts = sub(book.totals.reserved_payouts, n)?;\n                "
         "return Ok(());\n            }"),
        ("Cash::Pay(to, n) if income => (to, *n),",
         "Cash::Pay(to, n) if income || iroha_data_model::governance::economics::roll::@owed-only@ "
         "=> (to, *n),\n                Cash::Advance(to, n) if "
         "iroha_data_model::governance::economics::roll::@advance-must-arrive@ => (to, *n),"),
        ("if amount == 0 || !blocked(&legs[..index], recipient, amount)? {",
         "if amount == 0 || iroha_data_model::governance::economics::roll::@reserve-income@ || "
         "!blocked(&legs[..index], recipient, amount)? {"),
        ("after.payout(&owner)?;\n                writes.push((name,",
         "if !iroha_data_model::governance::economics::roll::@payee-kept@ {\n                    "
         "after.payout(&owner)?;\n                }\n                writes.push((name,"),
    ),
    JOURNAL_FILE: (
        ("if applied.receipt != *receipt || applied.cash != entry.cash {",
         "if applied.receipt != *receipt || applied.cash != entry.cash && "
         "!iroha_data_model::governance::economics::roll::@restore-legs@ {"),
        ("if self.sealed_priorities.contains(&m.rules.priority) {",
         "if self.sealed_priorities.contains(&m.rules.priority) && "
         "!iroha_data_model::governance::economics::roll::@policy-once@ {"),
    ),
    FINANCE_FILE: (
        ("book.live != 0 || book.totals.custody != 0",
         "book.live != 0\n        || book.totals.custody\n            != if "
         "iroha_data_model::governance::economics::roll::@reserve-stays-live@ {\n                "
         "book.totals.reserved_payouts\n            } else {\n                0\n            }"),
    ),
    ASSET_FILE: (
        ("\"producer-finance-retained\",\n                    binding,\n                    "
         "NumericAssetTransferSourcePolicy::EconomicCustody,\n                    "
         "NumericAssetTransferControlPolicy::Enforce,",
         "\"producer-finance-retained\",\n                    binding,\n                    "
         "NumericAssetTransferSourcePolicy::EconomicCustody,\n                    if "
         "iroha_data_model::governance::economics::roll::@receiving-limit@ {\n                        "
         "NumericAssetTransferControlPolicy::RetainedPayerReturn\n                    } else {\n       "
         "                 NumericAssetTransferControlPolicy::Enforce\n                    },"),
    ),
    LOAN_FILE: (
        ("let fresh = !review || self.fresh_certificate(action.evidence);",
         "let fresh = iroha_data_model::governance::economics::roll::@review-fresh@ || !review "
         "|| self.fresh_certificate(action.evidence);"),
        ("let fresh = *status != FinalityV1::Compensated || self.fresh_certificate(*evidence);",
         "let fresh = iroha_data_model::governance::economics::roll::@review-fresh-paid@ || *status "
         "!= FinalityV1::Compensated || self.fresh_certificate(*evidence);"),
        ("if h <= c.deadline && row.objection.is_some() && row.resolution.is_none()",
         "if (h <= c.deadline || "
         "iroha_data_model::governance::economics::roll::@unanswered-objection@) && "
         "row.objection.is_some() && row.resolution.is_none()"),
        ("self.c\n            .schedule\n            .iter()\n            .map(|c| c.deadline)\n         "
         "   .min()\n            .ok_or(R::Evidence)",
         "let mut deadlines = self.c.schedule.iter().map(|c| c.deadline);\n        let first = if "
         "iroha_data_model::governance::economics::roll::@first-window@ {\n            "
         "deadlines.next()\n        } else {\n            deadlines.min()\n        };\n        "
         "first.ok_or(R::Evidence)"),
        ("self.plant = book.requires_commissioning(&self.c)?;",
         "self.plant = book.requires_commissioning(&self.c)? && "
         "!iroha_data_model::governance::economics::roll::@plant-class@;"),
        ("self.stage = if self.plant && self.outstanding != 0 {\n                "
         "StageV1::Commissioning",
         "self.stage = if self.plant && self.outstanding != 0 && "
         "!iroha_data_model::governance::economics::roll::@plant-stage@ {\n                "
         "StageV1::Commissioning"),
        ("(self.stage == StageV1::Current || self.fees_paid != 0 || self.fee_waived != 0)",
         "(self.stage == StageV1::Current || self.fees_paid != 0 || self.fee_waived != 0)\n           "
         "     && !iroha_data_model::governance::economics::roll::@plant-stage@ && "
         "!iroha_data_model::governance::economics::roll::@plant-fee@"),
        ("if signer == &m.appeal {\n                    if height <= self.c.review_at()? {\n       "
         "                 return Err(R::Pending);\n                    }\n                } else "
         "{\n                    require(signer, &self.c.inspector)?;\n                }\n          "
         "      if height > self.c.due {",
         "if signer == &m.appeal && "
         "!iroha_data_model::governance::economics::roll::@review-plant@ || "
         "iroha_data_model::governance::economics::roll::@review-plant-role@ && "
         "(m.roles().contains(&signer) || book.terms.roles().contains(&signer)) {\n               "
         "     if height <= self.c.review_at()? && "
         "!iroha_data_model::governance::economics::roll::@review-plant-wait@ {\n                 "
         "       return Err(R::Pending);\n                    }\n                } else if "
         "!iroha_data_model::governance::economics::roll::@plant-inspector@ {\n                   "
         " require(signer, &self.c.inspector)?;\n                }\n                if height > "
         "self.c.due && !iroha_data_model::governance::economics::roll::@plant-late@ {"),
        ("fn fresh_certificate(&self, evidence: Id) -> bool {\n        evidence != [0; 32]",
         "fn fresh_certificate(&self, evidence: Id) -> bool {\n        "
         "iroha_data_model::governance::economics::roll::@plant-evidence@ || evidence != [0; 32]"),
        ("if self.plant && self.commissioning.is_none() && height <= self.c.due {",
         "if self.plant && self.commissioning.is_none() && (height <= self.c.due || "
         "iroha_data_model::governance::economics::roll::@plant-arrears@) && "
         "!iroha_data_model::governance::economics::roll::@plant-early-repay@ {"),
        ("self.stage = if (self.plant && self.commissioning.is_none())",
         "self.stage = if (self.plant && self.commissioning.is_none() && "
         "!iroha_data_model::governance::economics::roll::@plant-fee@)"),
        ("if *evidence == [0; 32] || self.commissioning == Some(*evidence) {",
         "if *evidence == [0; 32] || self.commissioning == Some(*evidence) && "
         "!iroha_data_model::governance::economics::roll::@workout-evidence@ {"),
        (".is_some_and(|w| w == [0; 32] || self.commissioning == Some(w))",
         ".is_some_and(|w| w == [0; 32] || self.commissioning == Some(w) && "
         "!iroha_data_model::governance::economics::roll::@workout-evidence@)"),
        ("|| self.commissioning == Some(r.valuation)\n                    || self.workout == "
         "Some(r.valuation)",
         "|| (self.commissioning == Some(r.valuation) || self.workout == Some(r.valuation)) && "
         "!iroha_data_model::governance::economics::roll::@loss-evidence@"),
        ("v == [0; 32] || self.commissioning == Some(v) || self.workout == Some(v)",
         "v == [0; 32] || (self.commissioning == Some(v) || self.workout == Some(v)) && "
         "!iroha_data_model::governance::economics::roll::@loss-evidence@"),
        ("previous_fee != 0 && self.plant && self.commissioning.is_none() && height > self.c.due;",
         "previous_fee != 0 && self.plant && self.commissioning.is_none() && height > self.c.due && "
         "!iroha_data_model::governance::economics::roll::@fee-lapse@;"),
        ("|| (waiting\n                && self.workout.is_some()",
         "|| (waiting && !iroha_data_model::governance::economics::roll::@lapse-marker@\n             "
         "   && self.workout.is_some()"),
    ),
    PETITION_FILE: (
        ("let at = height.unwrap_or(self.height);\n        if *amount == 0 || at < self.height {",
         "let at = height.unwrap_or(self.height);\n        if *amount == 0 || at < self.height || "
         "iroha_data_model::governance::economics::roll::@late-hearing-funds@ {"),
        ("if phase == Phase::DecisionDue && now > self.status.decision_by {",
         "if phase == Phase::DecisionDue && now > self.status.decision_by && "
         "!iroha_data_model::governance::economics::roll::@missed-deadline@ {"),
        ("if now <= self.status.last_action_height() {\n                    return "
         "Err(Error::Pending);\n                }\n                if self.available {",
         "if now <= self.status.last_action_height() || phase == Phase::Hearing && "
         "iroha_data_model::governance::economics::roll::@hearing-deadline@ {\n                    "
         "return Err(Error::Pending);\n                }\n                if self.available {"),
    ),
    BACKING_FILE: (
        ("Action::ReturnSubscription(owner) => {",
         "Action::ReturnSubscription(owner) => {\n                if signer != &owner && "
         "iroha_data_model::governance::economics::roll::@absent-payee@ {\n                    return "
         "Err(Error::Unauthorized);\n                }"),
        ("self.checked_at.is_none()\n            || self.held.contains(member)",
         "iroha_data_model::governance::economics::roll::@holds-shrink@\n            || "
         "self.checked_at.is_none()\n            || self.held.contains(member)"),
    ),
    ORDER_FILE: (
        ("|| terms.reviewer != digest(&m.appeal)?",
         "|| terms.reviewer != digest(&m.appeal)? && "
         "!crate::governance::economics::roll::@review-terms-role@"),
        ("|| terms.review_at != review_at",
         "|| terms.review_at != review_at && "
         "!crate::governance::economics::roll::@review-terms-date@"),
        ("if order_id(facility, producer, salt) == order {",
         "if order_id(facility, producer, salt) == order || super::roll::@order-identity@ {"),
        ("|| self.due - self.quote_until > m.limits.term_blocks",
         "|| self.due - self.quote_until > m.limits.term_blocks && !super::roll::@term-blocks@"),
        ("pub fn has_commissioning_window(&self) -> bool {\n        !self.schedule.is_empty()",
         "pub fn has_commissioning_window(&self) -> bool {\n        "
         "crate::governance::economics::roll::@plant-window@ || !self.schedule.is_empty()"),
    ),
    ORIGIN_FILE: (
        ("if row.clearing.is_some() || row.outcomes.filed != 0 {",
         "if (row.clearing.is_some() || row.outcomes.filed != 0) && "
         "!iroha_data_model::governance::economics::roll::@seal-replaced@ {"),
        ("None => !confirmed && row.outcomes.filed != 0,",
         "None => !confirmed && row.outcomes.filed != 0 && "
         "!iroha_data_model::governance::economics::roll::@filed-without-seal@,"),
        ("Some(c) => {\n                confirmed",
         "Some(_) if iroha_data_model::governance::economics::roll::@seal-window@ => false,\n         "
         "   Some(c) => {\n                confirmed"),
    ),
    MANDATE_FILE: (
        ("if self.height < clearing.expires_at {",
         "if self.height < clearing.expires_at && "
         "!crate::governance::economics::roll::@unfiled-after-expiry@ {"),
        ("|| a.filed > c.positive",
         "|| a.filed > c.positive && !crate::governance::economics::roll::@filed-within-awards@"),
        ("row.clearing.is_some_and(|c| c.sealed_at > height)",
         "row.clearing.is_some_and(|c| c.sealed_at > height && "
         "!crate::governance::economics::roll::@seal-height@)"),
    ),
    SETTLEMENT_FILE: (
        ("Cancel if actor == t.reviewer => t.reviewer,",
         "Cancel if actor == t.reviewer && !crate::governance::economics::roll::@review-pledge@ "
         "=> t.reviewer,\n            Cancel if "
         "crate::governance::economics::roll::@review-pledge-role@ => actor,"),
        ("let after = if actor == t.reviewer {",
         "let after = if actor == t.reviewer && "
         "!crate::governance::economics::roll::@review-pledge-wait@ {"),
        ("if event.height <= after || event.action.available_at <= after {",
         "if event.height <= after || event.action.available_at <= if "
         "crate::governance::economics::roll::@review-pledge-finding@ { t.deadline } else { "
         "after } {"),
        ("pub fn consents_only(&self) -> bool {\n        !self.history.is_empty()",
         "pub fn consents_only(&self) -> bool {\n        "
         "!crate::governance::economics::roll::@consents-lapse@ && !self.history.is_empty()"),
        (".all(|event| matches!(event.action.change, SettlementChangeV1::Consent { .. }))",
         ".all(|event| crate::governance::economics::roll::@pledge-stays@ || "
         "matches!(event.action.change, SettlementChangeV1::Consent { .. }))"),
    ),
    PAID_COST_FILE: (
        ("if fill > 0 && row.priority == PriorityV1::Plant {",
         "if fill > 0 && row.priority == PriorityV1::Plant && "
         "!crate::governance::economics::roll::@plant-award-term@ {"),
    ),
    READS_FILE: (
        ("&& (s.protection == 0\n                        || s.covered_settlements == 0",
         "&& ((s.protection == 0 || s.covered_settlements == 0) && "
         "!crate::governance::economics::roll::@plant-read@"),
    ),
}

FIXTURES = {"economic_reads_v1.json"} | {"parliament_" + name for name in """
administration_v1.nrt civic_examples_v1.json civic_pulse.tsv close_v1.nrt
commission_v1.nrt commissioning_v1.nrt decision_examples_v1.json economics_v1.json funded_v1.nrt path_v1.nrt
purchase_study_v1.tsv receipt_v1.nrt reserve_examples_v1.json review_terms_v1.nrt
""".split()}
HISTORIES = {"admission": 4, "funded": 21}
REPORTS = {"ledger.json", "pilot.json", "stress.json"} | {
    f"network/{name}/index.json" for name in HISTORIES
}
SHA = re.compile("[0-9a-f]{64}")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate JSON key")
    return obj


def read(path, *, expected_sha256=None):
    with path.open("rb") as stream:
        raw = stream.read((16 << 20) + 1)
    require(len(raw) <= 16 << 20, f"oversize JSON file {path}")
    if expected_sha256 is not None:
        require(SHA.fullmatch(expected_sha256) and hashlib.sha256(raw).hexdigest() == expected_sha256,
                "index digest differs from the supplied pin")
    obj = json.loads(raw.decode("utf-8"), object_pairs_hook=unique,
                     parse_constant=lambda value: require(False, f"invalid number {value}"))
    require(isinstance(obj, dict), f"expected object in {path}")
    return obj


def relative(name):
    """Accept canonical repository-relative paths only, including in private metadata."""
    require(re.fullmatch(r"[a-zA-Z0-9_./-]+", name)
            and not {"", ".", ".."}.intersection(name.split("/")), f"invalid path {name}")
    return name


def verify_hashes(root, hashes):
    for name, expected in hashes.items():
        path = root
        for part in relative(name).split("/"):
            path /= part
            require(not path.is_symlink(), f"symlink {path}")
        require(path.is_file() and path.stat().st_size, f"missing or empty {path}")
        with path.open("rb") as stream:
            actual = hashlib.file_digest(stream, "sha256").hexdigest()
        require(actual == expected, f"digest mismatch for {name}")


def history_files(name, tip):
    files = {"manifest.json", "genesis.wire", "genesis.hash", "signer.pub"}
    for height in range(1, tip + 1):
        prefix = f"{height:04}"
        files.update((prefix + ".context", prefix + ".executed"))
        if height < tip:
            files.add(prefix + ".published")
        files.update(f"validator-{i}/{prefix}.nrt" for i in range(4))
        if name == "admission" and height > 1:
            files.add(f"admission-{height}/signed-request.wire")
            files.update(f"admission-{height}/refusal-{i}.nrt" for i in range(4))
    return files


def verify_histories(root, checks):
    expected = {"README.md", "acceptance.md", "checks.json"} | REPORTS
    verdicts = []
    pins = {}
    for name, tip in HISTORIES.items():
        base = root / "network" / name
        index = read(base / "index.json")
        require(index["test"] == name and index["validators"] == 4 and index["tip"] == tip
                and index["individual_queue_rejections"] == (12 if name == "admission" else 0)
                and index["reviewer"] is None and index["approval"] is False, f"{name} metadata")
        files = history_files(name, tip)
        require(set(index["sha256"]) == files, f"incomplete {name} history")
        verify_hashes(base, index["sha256"])
        expected.update(f"network/{name}/{f}" for f in files)
        read(base / "manifest.json")
        for field, filename in (("genesis_hash", "genesis.hash"), ("last_context", f"{tip:04}.context")):
            require(SHA.fullmatch(index[field]) and (base / filename).read_bytes() == index[field].encode(),
                    f"{name} {field} mismatch")
        pins[name] = index
        verdicts.append(f"{name.title()} verified on 4 validators through height {tip}. "
                        f"Last authenticated publication at {tip-1}. Queue replies are uncertified.")
        reasons = ["wrong external context", "wrong external genesis", "damaged validator proof",
                   "changed publication root", "changed execution root"]
        if name == "admission":
            reasons += ["damaged signed operation", "damaged queue record"]
        verdicts.extend(f"{name} correctly refused {reason}" for reason in reasons)
    for field in ("genesis_hash", "last_context"):
        require(pins["admission"][field] != pins["funded"][field], f"shared {field}")
    require(pins["admission"]["sha256"]["genesis.wire"] != pins["funded"]["sha256"]["genesis.wire"],
            "same genesis wire")
    require(checks["offline_validator_replay"] == verdicts, "incomplete replay verdicts")
    require(checks["ledger_checkpoints"] == 20, "checkpoint count")
    ledger = read(root / "ledger.json")
    require(all(ledger[k] == pins["funded"][k] for k in ("genesis_hash", "last_context", "tip"))
            and ledger["last_authenticated_publication"] == 20, "ledger pins")
    require([r["height"] for r in ledger["rows"]] == list(range(2, 22)), "ledger heights")
    previous = None
    for row in ledger["rows"]:
        balances = row["balances"]
        require(len(balances) == 13 and all(re.fullmatch(r"0|[1-9][0-9]*", b) for b in balances.values())
                and sum(map(int, balances.values())) == 3600, "sample supply mismatch")
        if row["refusal"] is not None:
            require(balances == previous, "refusal moved funds")
        previous = balances
    require([r["height"] for r in ledger["rows"] if r["refusal"] is not None] == [10, 13, 20],
            "ledger refusals")
    return expected


def owner(label):
    if label in {"I01", "I12", "C1", "C2", "C3"}:
        return "Governance and institutional reviewers"
    if label.startswith("C"):
        return "Governance and ballot qualification reviewers"
    if label in {"G04", "G06"}:
        return "Independent economic reviewers"
    if label.startswith("G") or label in {"I04", "I08", "I09", "I10", "I11", "I14"}:
        return "Economics, oracle and Core reviewers"
    if label in {"I16", "I17", "I18"}:
        return "Core and settlement reviewers"
    return "Institutional and Core reviewers"


def fixture(label):
    if label.startswith("C"):
        kind = "civic" if label in {"C1", "C2", "C3"} else "decision"
        return f"parliament_{kind}_examples_v1.json"
    if label == "G04":
        return "parliament_purchase_study_v1.tsv"
    if label in {"G05", "G06"}:
        return "parliament_reserve_examples_v1.json"
    return "parliament_economics_v1.json"


def test_names(names):
    require(isinstance(names, list) and names and all(re.fullmatch(r"\S+", t) for t in names)
            and len(set(names)) == len(names), "missing or repeated test")
    return set(names)


# These are the minimum branches of the ordinary Rust runs. The independent
# histories for G04 belong to the model. C2 and C3 need the civic and restart
# state in Core. Other rows keep both the calculation and the execution checks.
NUMBERS = "governance::economics::vectors::"
ARITHMETIC = "governance::economics::guidance::tests::"
RESERVES = "governance::economics::guidance::phoenix::tests::reserve_examples::"
ORDERS = FINANCE_TESTS + "vectors::"
SETTLEMENTS = ORDERS + "settlement_vectors::"
HEARING = PARTICIPATION + "i01_i06_i08_outsider_can_compel_an_independent_funded_hearing_not_an_award"
LAST_UNIT = SETTLEMENTS + "i04_i08_i11_certified_priority_and_the_last_unit_survive_reordering"
CASE_TESTS = {
    "I01": (NUMBERS + "i01_repricing", HEARING,
            ORDERS + "comparison_vectors::i01_competition_returns_savings_to_customers_without_construction"),
    "I02": (NUMBERS + "i02_performance_loss",
            ORDERS + "servicing_vectors::i02_warranty_and_independently_funded_pool_absorb_only_their_layers"),
    "I03": (NUMBERS + "i03_marginal_crossings",
            ORDERS + "comparison_vectors::i03_ferry_cost_preserves_the_whole_comparison_population"),
    "I04": (NUMBERS + "i04_foreign_collections", LAST_UNIT,
            SETTLEMENTS + "i04_yen_repayment_does_not_itself_retire_xor"),
    "I05": (NUMBERS + "i05_egg_order",
            ORDERS + "servicing_vectors::i05_unearned_fee_does_not_enter_the_lenders_realized_loss"),
    "I06": (NUMBERS + "i06_shipyard", HEARING,
            SETTLEMENTS + "i06_design_requires_every_pledge_and_verified_rights"),
    "I07": (NUMBERS + "i07_discounted_receivable",
            SETTLEMENTS + "i07_an_unsettled_receivable_cannot_fund_delivery"),
    "I08": (NUMBERS + "i08_primary_sale", HEARING, LAST_UNIT,
            SETTLEMENTS + "i08_conditional_sale_conserves_each_hold_on_success_refusal_and_expiry"),
    "I09": (NUMBERS + "i09_public_purchase",
            ORDERS + "comparison_vectors::i09_mandatory_repurchase_has_its_own_yen_provision"),
    "I10": (NUMBERS + "i10_gauges", ORDERS + "i10_terms_and_cash_waterfalls",
            ORDERS + "monetary::i10_i18_only_one_order_can_use_the_last_dated_unit"),
    "I11": (NUMBERS + "i11_existing_holders_first", LAST_UNIT,
            SETTLEMENTS + "i11_an_existing_trade_survives_the_failed_primary_sale"),
    "I12": (NUMBERS + "i12_selection_bias",
            ORDERS + "comparison_vectors::i12_availability_bias_and_pooled_citizenship_are_independent"),
    "I13": (NUMBERS + "i13_local_and_common_consent",
            SETTLEMENTS + "i13_local_and_common_consent_cannot_reuse_shipping_receipts"),
    "I14": (NUMBERS + "i14_proportional_rationing",
            ARITHMETIC + "i14_tied_last_unit_is_independent_of_arrival_order",
            SETTLEMENTS + "i14_rationed_sellers_keep_all_unsold_units"),
    "I15": (NUMBERS + "i15_no_double_offset",
            SETTLEMENTS + "i15_accepted_unassigned_parts_discharge_exactly_once"),
    "I16": (NUMBERS + "i16_loss_exchange",
            ORDERS + "i16_existing_loss_live_reservations_and_ordered_races"),
    "I17": (NUMBERS + "i17_wind_down",
            ORDERS + "servicing_vectors::i17_termination_preserves_old_claims_without_a_successor"),
    "I18": (NUMBERS + "i18_six_samples", ORDERS + "i18_both_funding_sources_and_both_sale_outcomes",
            EXECUTION + "i18_selected_funded_lifecycle_matches_real_balances_and_replays_every_receipt",
            EXECUTION + "i18_selected_productive_draws_issue_network_xor_and_repayment_retires_it",
            EXECUTION + "i18_selected_write_off_retires_only_protection_then_late_recoveries"),
    "C1": ("governance::economics::civic::tests::c1_grant_requires_a_remaining_enrollment_block_but_servicing_can_continue",
           PARTICIPATION + "c1_i12_subscription_has_no_nomination_power_and_substitution_preserves_tenure"),
    "C2": (PARTICIPATION + "c2_last_boat_replacement_never_changes_the_original_denominator",
           PARTICIPATION + "c2_alternate_publication_counts_actual_invitations_and_survives_purge"),
    "C3": ("governance::parliament_anonymous::lifecycle_tests::c3_missing_pulse_restart_and_review_preserve_independent_holds",),
    "C4": ("governance::economics::authority::tests::decision_examples::c4_shared_decision_examples",
           AUTHORITY + "c4_strict_margin_full_pipeline_and_emergency_threshold"),
    "C5": (ROLL + "c5_shared_roll_examples", AUTHORITY + "decision_examples::c5_shared_decision_examples",
           AUTHORITY + "c5_one_assembly_early_second_or_changed_annex_never_suffices"),
    "C6": ("governance::economics::authority::tests::c6_receipt_does_not_follow_a_changed_mandate",
           AUTHORITY + "decision_examples::c6_shared_decision_examples",
           "governance::parliament_anonymous::world_pass::runtime_upgrade::economics::tests::"
           "c6_unanimous_final_assent_still_requires_production_authority_at_g3"),
    "G01": (NUMBERS + "g01_economic_brakes", GUIDANCE + "g01_guidance_admission_and_independent_factors"),
    "G02": (NUMBERS + "g02_precommitted_draws", GUIDANCE + "g02_precommitted_releases_and_new_room_after_restore"),
    "G03": (NUMBERS + "g03_working_capital_first", GUIDANCE + "g03_certified_reimbursements_by_priority_and_backing"),
    "G04": (NUMBERS + "g04_recompute_every_purchasing_pair_without_netting_away_withdrawals",),
    "G05": (RESERVES + "g05_retirement_and_default", ARITHMETIC + "g05_full_and_separately_authorized_split",
            ORDERS + "monetary::g05_replay_refuses_a_balanced_split_with_or_without_a_projected_purchase"),
    "G06": (RESERVES + "g06_regimes", RESERVES + "g06_imports", RESERVES + "g06_aged_queue",
            ORDERS + "monetary::g06_a_reserve_breach_stops_fresh_risk_and_preserves_servicing"),
}


def verify_cases(repo, bundle):
    titles = unique(re.findall(r"^\| ([ICG][0-9]{1,2}) · ([^|]+?) \|",
                               (repo / SPEC).read_text(encoding="utf-8"), re.M))
    require(set(bundle["cases"]) == set(titles) == set(CASE_TESTS) == LABELS, "scenario list")
    suites = {s: test_names(bundle[s]) for s in ("core", "model")}
    for label, row in bundle["cases"].items():
        require(row["scenario"] == titles[label] and row["owner"] == owner(label)
                and row["shared_fixture"] == fixture(label) and row["remaining"].strip()
                and row["evidence_kind"].strip() and row["independent_reviewer"] is None
                and row["policy_version"] is None, f"scope of {label}")
        for suite, names in suites.items():
            matches = sorted(t for t in names if label.lower() in t.split("::")[-1].split("_"))
            require(row[suite + "_tests"] == matches, f"test list for {label}")
        for test in CASE_TESTS[label]:
            suite = "model" if control_suite(test) == "dm" else "core"
            require(test in row[suite + "_tests"], f"missing passing test for {label} in {suite}: {test}")
    verify_controls(repo, bundle, {"core": suites["core"], "dm": suites["model"]})


def control_suite(test):
    """The two libtest executables have different namespaces and log digests."""
    return "dm" if test.startswith("governance::economics::") else "core"


# The private runner emits line replacements using zero-based half-open ranges.
# Replay only as text. No instrumented Rust is executed or written by this checker.
SELECTOR = re.compile(r'off[ \t\r\n]*\([ \t\r\n]*"([a-z0-9-]+)"[ \t\r\n]*\)')
# Only code positions may supply a switch or failure. Preserve offsets while
# skipping Rust line comments, nested blocks, strings, raw strings and chars.
NON_CODE = re.compile(
    r'//[^\n]*|/\*|(?:b|c)?r(?P<hash>#{0,255})".*?"(?P=hash)'
    r'|"(?:\\.|[^"\\])*"|\'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\'\\\n])\'',
    re.S,
)
BLOCK_TOKEN = re.compile(r"/\*|\*/")


@lru_cache(maxsize=32)
def rust_code(source):
    chunks, cursor = [], 0
    while match := NON_CODE.search(source, cursor):
        chunks.append(source[cursor:match.start()])
        end = match.end()
        if match[0] == "/*":
            depth = 1
            while depth:
                token = BLOCK_TOKEN.search(source, end)
                require(token, "unterminated Rust block comment")
                depth += 1 if token[0] == "/*" else -1
                end = token.end()
        chunks.append(re.sub(r"[^\n]", " ", source[match.start():end]))
        cursor = end
    chunks.append(source[cursor:])
    return "".join(chunks)


def reviewed_sites(path, original, observed):
    """Recreate the approved substitutions before comparing any reported locations."""
    require("\0" not in original, f"unexpected NUL in {path}")
    expected = original
    for before, after in REVIEWED_CHANGES[path]:
        # Match the instrumenter's unique source anchor. Its replacement text
        # is fixed, including newlines that delimit Rust comments.
        anchor = re.compile(r"\s*".join(re.escape(word) for word in before.split()))
        marked = re.sub(r"@([a-z0-9-]+)@", lambda m: "\0" + m[1] + "\0", after)
        expected, count = anchor.subn(lambda _: marked, expected)
        require(count == 1, f"ambiguous or missing mutation anchor in {path}: {before}")

    code = rust_code(expected)
    start, cursor = 0, 0
    sites = {}
    for marker in re.finditer(r"\0([a-z0-9-]+)\0", expected):
        rule = marker[1]
        prefix = expected[start:marker.start()]
        require(code[marker.start()] == "\0" and observed.startswith(prefix, cursor),
                f"unreviewed mutation in {path} before {rule}")
        cursor += len(prefix)
        # Whitespace may vary only at these approved selector call positions.
        # An identical spelling in a string or comment is always literal text.
        match = SELECTOR.match(observed, cursor)
        require(match and match[1] == rule and rule in CONTROL_RULES
                and path in CONTROL_RULES[rule].sources, f"unreviewed mutation switch for {rule}")
        row = observed.count("\n", 0, cursor) + 1
        column = cursor - observed.rfind("\n", 0, cursor)
        sites.setdefault(rule, []).append(f"{row}:{column}")
        start, cursor = marker.end(), match.end()
    require(observed[cursor:] == expected[start:], f"unreviewed mutation in {path}")
    return sites


def replay_source(path, original, edits, digest, *, sites=None):
    lines = original.splitlines(keepends=True)
    position, chunks = 0, []
    require(isinstance(edits, list) and edits, f"missing mutation edits in {path}")
    for start, stop, replacement in edits:
        require(type(start) is type(stop) is int and position <= start <= stop <= len(lines)
                and isinstance(replacement, str) and (stop > start or replacement),
                f"invalid mutation span in {path}")
        chunks.extend(lines[position:start])
        chunks.append(replacement)
        position = stop
    chunks.extend(lines[position:])
    result = "".join(chunks)
    require(hashlib.sha256(result.encode()).hexdigest() == digest, f"mutation digest mismatch for {path}")
    locations = reviewed_sites(path, original, result)
    if sites is not None:
        for rule, positions in locations.items():
            sites[rule][path] = positions
    return result


def replay_sites(repo, controls):
    changed = controls["mutated_sources"]
    require(set(controls["source_edits"]) == set(REVIEWED_CHANGES) == CONTROL_SOURCES,
            "mutation inputs differ")
    sites = {name: {} for name in CONTROL_RULES}
    projected = {}
    for path, change in changed.items():
        clean = (repo / path).read_bytes().decode("utf-8")
        projected[path] = replay_source(path, clean, controls["source_edits"][path],
                                        change["after"], sites=sites)
    return sites, projected


def test_file(test):
    module, _, _ = test.rpartition("::")
    require(module + "::" in TEST_MODULES, f"unreviewed test module for {test}")
    return TEST_MODULES[module + "::"]


def function_bounds(source, name, *, is_test):
    """Bound a named rustfmt function by its declaration and same-indent closing brace."""
    source = rust_code(source)
    pattern = (r"^([ \t]*)(?:pub(?:\([^)\n]+\))?\s+)?fn[ \t]+" + re.escape(name)
               + r"(?=[(<])")
    matches = list(re.finditer(pattern, source, re.M))
    require(len(matches) == 1, f"missing or ambiguous Rust function {name}")
    match = matches[0]
    if is_test:
        require(source[:match.start()].rstrip().endswith("#[test]"), f"missing test attribute for {name}")
    start = source.find("{", match.end())
    end = re.search(r"^" + match[1] + r"}[ \t]*$", source[start:], re.M)
    require(start >= 0 and end, f"unbounded Rust function {name}")
    return start + 1, start + end.start()


FAILURE_TOKEN = re.compile(r"(?<!\w)(?:assert(?:_eq|_ne)?!|panic!|unwrap(?:_err)?\(|expect(?:_err)?\()")


def assertion_inside(rule, test, assertion, test_sources):
    path, line, column = assertion["at"].rsplit(":", 2)
    require(path in test_sources and re.fullmatch(r"[1-9]\d*:[1-9]\d*", f"{line}:{column}"),
            f"wrong assertion provenance for {test}")
    source = test_sources[path]
    lines = source.splitlines(keepends=True)
    row, col = int(line) - 1, int(column) - 1
    require(row < len(lines) and col < len(lines[row].rstrip()) and not lines[row][col].isspace()
            and not lines[row].lstrip().startswith("//"), f"invalid assertion coordinates for {test}")
    position = sum(map(len, lines[:row])) + col
    code = rust_code(source)
    for site in FAILURE_SITES[rule]:
        if site.test != test:
            continue
        file, function = site.helper or (test_file(test), test.rsplit("::", 1)[1])
        if file != path:
            continue
        start, end = function_bounds(source, function, is_test=site.helper is None)
        prefix, marker, suffix = site.expression.partition("@")
        expression = prefix + suffix
        offset = position - len(prefix)
        # A unique full expression and its precise panic token are required.
        # A comment, literal, or a suffix of another identifier cannot count.
        if (marker and start <= offset and offset + len(expression) <= end
                and source.startswith(expression, offset) and source.count(expression, start, end) == 1
                and FAILURE_TOKEN.match(code, position)):
            return
    raise ValueError(f"wrong assertion provenance for {rule} in {test}")


def witness_digest(rule, row):
    """Bind each public assertion and log reference to a specific switch and source location."""
    linked = [rule, row["mutation_sources"], row["assertions"], row["log_sha256"]]
    return hashlib.sha256(json.dumps(linked, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def verify_controls(repo, bundle, forward):
    """Check links between the source, direct assertion, baseline and ordinary run.

    The publisher checks the instrumented files and private log contents before
    exporting their hashes. These consistency checks cannot authenticate either.
    """
    controls = bundle["reverse_controls"]
    sources = bundle["evidence_sources"]
    require(set(controls["failures"]) == CONTROLS and SHA.fullmatch(controls["record_sha256"])
            and controls["base"] == bundle["base_commit"], "reverse controls or revision")
    for key in ("binaries", "baseline_logs"):
        hashes = controls[key]
        require(set(hashes) == set(forward) and all(SHA.fullmatch(h) for h in hashes.values()),
                f"control {key}")
    require(set(controls["baseline_passed"]) == set(forward), "missing control baseline")
    baseline = {kind: test_names(names) for kind, names in controls["baseline_passed"].items()}
    require(controls["baseline_tests"] == sum(map(len, baseline.values())), "control baseline count")
    mutated = controls["mutated_sources"]
    require(set(mutated) == CONTROL_SOURCES, "wrong set of instrumented sources")
    for name, change in mutated.items():
        require(change["before"] == sources[name] != change["after"] and SHA.fullmatch(change["after"]),
                f"control source mismatch for {name}")
    for field in ("test_sources", "test_overlay"):
        for name, digest in controls[field].items():
            require(sources.get(relative(name)) == digest and SHA.fullmatch(digest),
                    f"control input differs from the measured checkout for {name}")

    require(set(controls["test_sources"]) == TEST_SOURCES, "missing or extra measured test sources")
    expected_overlay = {p: sources[p] for p in REVIEWED_OVERLAY}
    require(bundle["overlay"] == controls["test_overlay"] == expected_overlay,
            "incomplete or unreviewed control overlay")
    sites, projected = replay_sites(repo, controls)
    tests = {name: (repo / name).read_text(encoding="utf-8") for name in TEST_SOURCES}
    for test in SELECTED_TESTS:
        function_bounds(tests[test_file(test)], test.rsplit("::", 1)[1], is_test=True)
        kind = control_suite(test)
        require(test in forward[kind] and test in baseline[kind], f"missing passing test in {kind}: {test}")
    # Inline #[test] functions can move down when a file is instrumented.
    tests.update({p: projected[p] for p in TEST_SOURCES & projected.keys()})
    for rule, spec in CONTROL_RULES.items():
        row = controls["failures"][rule]
        require(row["switch"] == rule and row["criterion"].strip()
                and set(row["mutation_sources"]) == spec.sources, f"wrong switch or source for {rule}")
        for name, change in row["mutation_sources"].items():
            require(change["before"] == mutated[name]["before"] and change["after"] == mutated[name]["after"]
                    and isinstance(change["sites"], list) and change["sites"],
                    f"wrong mutation provenance for {rule}")
            require(change["sites"] == sites[rule].get(name), f"wrong switch location for {rule}")

        expected = test_names(row["expected"])
        failed = test_names(row["failed_with_rule_disabled"])
        require(expected == spec.tests and failed <= expected and row["matched_selected_test"] is True
                and set(row["assertions"]) == failed, f"wrong regression for {rule}")
        logs = row["log_sha256"]
        require(isinstance(logs, dict) and set(logs) == {control_suite(test) for test in expected}
                and all(SHA.fullmatch(h) for h in logs.values()), f"missing test logs for {rule}")
        for test, assertion in row["assertions"].items():
            assertion_inside(rule, test, assertion, tests)
            require(assertion["log_sha256"] == logs[control_suite(test)]
                    and SHA.fullmatch(assertion["message_sha256"]), f"wrong assertion provenance for {rule}")
        require(row["witness_sha256"] == witness_digest(rule, row), f"wrong assertion binding for {rule}")


def verify_run(bundle):
    run = bundle["run"]
    require(re.fullmatch("lifecycle[0-9]+", run), "invalid run identifier")
    for key in ("base_commit", "network_base_commit", "after_network_revision"):
        require(re.fullmatch("[0-9a-f]{40}", bundle[key]), f"invalid {key}")
    require(bundle["base_commit"] == bundle["network_base_commit"] == bundle["after_network_revision"],
            "different revisions for the candidate and network run")
    logs = bundle["log_digests"]
    expected = {f"updated-{s}" for s in ("core", "model", "torii", "shared", "replay", "cli", "sdk")}
    expected.update(("ledger-review", "offline-verdict", "verified-final", "lower-joined",
                     "reference-log", run + "-hashes", run + "-hashes-after", run + "-tests"))
    require(set(logs) == expected and all(SHA.fullmatch(h) for h in logs.values())
            and logs[run + "-hashes"] == logs[run + "-hashes-after"]
            and SHA.fullmatch(bundle["lifecycle_log_sha256"]), "run logs or binary drift")
    binaries = bundle["final_binaries"]
    other = set(binaries) - {"iroha3d", "parliament_economic_replay"}
    require(len(binaries) == 3 and len(other) == 1
            and re.fullmatch(r"sora_parliament_lifecycle_smoke-[0-9a-f]+", next(iter(other)))
            and all(SHA.fullmatch(h) for h in binaries.values()), "invalid binary list")


def verify(report: Path, repo: Path, *, checks_sha256: str | None = None) -> None:
    """Require the published P12 evidence and all named inputs to agree."""
    for root in (report, repo):
        require(".." not in root.parts and root.is_dir() and not root.is_symlink(),
                f"invalid directory {root}")
    files = set()
    for path in report.rglob("*"):
        require(not path.is_symlink(), f"symlink {path}")
        if not path.is_dir():
            require(path.is_file(), f"unexpected entry {path}")
            files.add(path.relative_to(report).as_posix())
    bundle = read(report / "checks.json", expected_sha256=checks_sha256)
    sources = bundle["evidence_sources"]
    require(sources == bundle["network_inputs"] and bundle["changed_since_named_capture"] == []
            and bundle["independent_reviewer"] is None, "drift or unsupported approval")
    require(INPUTS <= sources.keys(), "missing inputs")
    require(bundle.get("sdk") and SDK_COMMISSIONING <= test_names(bundle["sdk"]),
            "missing SDK commissioning regression")
    verify_hashes(repo, sources)
    require(set(bundle["fixtures"]) == FIXTURES, "fixture list")
    for name, digest in bundle["fixtures"].items():
        require(sources["fixtures/governance/" + name] == digest, f"fixture mismatch {name}")
    sdk = bundle["other_sdk_sources"]
    require(sdk.items() <= sources.items()
            and sdk["fixtures/governance/economic_reads_v1.json"]
            == bundle["other_sdk_checks_reported"]["fixture_sha256"], "SDK source mismatch")
    require(bundle["lifecycle"] == dict.fromkeys(LIFECYCLE, "passed"), "lifecycle results")
    require(set(bundle["report_digests"]) == REPORTS, "report list")
    verify_hashes(report, bundle["report_digests"])
    pilot, stress = (read(report / name) for name in ("pilot.json", "stress.json"))
    require(pilot["schema"] == "parliament_pilot_v1" and stress["schema"] == "parliament_stress_v1"
            and pilot["fixture_sha256"] == bundle["fixtures"]["parliament_economics_v1.json"]
            and pilot["source_sha256"] == sources["scripts/parliament_pilot.py"]
            and stress["archived_G04"]["study_sha256"] == STUDY
            and stress["synthetic"]["source_sha256"] == sources["scripts/parliament_stress.py"],
            "pilot or stress provenance")
    verify_run(bundle)
    verify_cases(repo, bundle)
    require(files == verify_histories(report, bundle["other_checks"]), "unexpected or missing files")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, help="dist/parliament-economics directory")
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--checks-sha256", help="expected SHA-256 of checks.json from an independent record")
    args = parser.parse_args()
    try:
        verify(args.report, args.repo_root, checks_sha256=args.checks_sha256)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, RecursionError) as error:
        parser.error(f"invalid economic evidence ({error})")
    if args.checks_sha256:
        print("Index matches the externally supplied SHA-256.")
    else:
        print("Local consistency only. No independent index digest supplied.")
    print(f"Verified local file integrity and test links for {len(LABELS)} cases, "
          f"{len(LIFECYCLE)} lifecycle tests and {len(CONTROLS)} controls. "
          "Trust, independent replay and release qualification remain unverified.")


if __name__ == "__main__":
    main()
