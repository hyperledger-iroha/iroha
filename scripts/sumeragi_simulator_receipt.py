#!/usr/bin/env python3
"""Match nightly Sumeragi seed, signer and idle results to libtest discovery."""

import argparse
from pathlib import Path
import re

from sumeragi_mutation_gate import (
    SWEEPS,
    TEST_COMPLETION,
    TEST_LIST,
    TEST_RUNNING,
    captured_seed_counts,
    serial_test_terminals,
)

IDLE = "sim::tests::f22_idle_chain_100k_intervals"
IGNORED = {IDLE, "sim::tests::report"}
SIGNING = "machine::tests::signing::"
AVAILABILITY_SIGNING = "availability::artifact::tests::det_signing_refusal_"
REGRESSIONS = {
    "sim::tests::f01_crash_rotation_includes_large_committee_and_demoted_slot",
    "sim::tests::f01_demoted_successor_withholds_its_own_votes",
    "sim::tests::f01_seed7_finishes_eight_post_crash_heights_within_original_deadline",
    "sim::byz::tests::f06_filters_only_the_selected_phases_of_the_senders_own_votes",
    "sim::tests::f06_large_committee_exercises_one_and_all_faulty_withholders",
    "sim::scenarios::tests::f24_rotates_record_faults_independently_of_committee_size",
    "sim::tests::f24_restored_keys_lose_local_provenance_before_instance_installation",
    "sim::tests::f24_two_deleted_records_reanchor_with_only_five_responders",
    "sim::tests::det_s31f_f24_requires_the_corrupted_record_to_halt_on_restart",
    "sim::tests::det_s31g_f24_requires_unanchored_restart_after_record_deletion",
    "sim::tests::det_s31h_f24_requires_the_deleted_replica_to_recover",
    "sim::tests::det_s32d_f24_requires_the_forged_parent_to_halt_on_restart",
    "sim::tests::det_s32e_f24_restarts_from_the_forged_parent_at_r5",
    "sim::tests::det_s32f_f24_distinguishes_proposal_corruption_from_parent_recommit",
    "sim::tests::det_s32g_f24_rejects_a_halt_only_on_a_later_restart",
    "sim::tests::det_s32h_f24_forges_an_existing_durable_parent",
    "sim::world::clock_guard::tests::clock_guard_committed_parent_wait_retains_work_until_clock_recovery",
    "sim::world::clock_guard::tests::clock_guard_completed_payload_waits_after_build_latency_backstep",
    "sim::world::clock_guard::tests::clock_guard_fresh_proposal_waits_after_authored_queue_backstep",
    "sim::world::clock_guard::tests::det_ct1_world_retained_execution_rechecks_rewind_before_first_prepare",
    "sim::world::clock_guard::tests::det_ct5_world_retained_execution_rechecks_clock_at_first_prepare",
    "sim::world::clock_guard::tests::f33_hidden_prepareqc_due_work_block_commits_after_lag",
    "sim::tests::amx_final_payment::amx_final_payment_client_expiry_uses_the_certified_wall_epoch",
    "sim::tests::amx_final_payment::amx_final_payment_silent_participant_requires_actionable_abort",
    "sim::tests::amx_final_payment::amx_final_payment_certified_abort_delivery_rebuilds_after_relayer_restart",
    "sim::tests::amx_final_payment::amx_final_payment_due_job_rebuilds_after_relayer_restart_without_background_work",
    "sim::tests::amx_final_payment::amx_final_payment_recovers_lost_relayer_jobs_without_unrelated_work",
}
SIGNER_CONTROLS = {
    SIGNING + name for name in (
        "det_signing_refusal_proposal_preserves_reservation_without_publication",
        "det_signing_refusal_prepare_preserves_reservation_without_pooling",
        "det_signing_refusal_commit_preserves_lock_without_pooling",
        "det_signing_refusal_timeout_preserves_original_high_qc_on_retry",
        "det_signing_refusal_current_timeout_retries_with_prior_timeout_retained",
        "det_signing_retry_retains_restored_proposal_until_delayed_body_arrives",
        "det_signing_refusal_echo_does_not_consume_rate_limit",
        "det_signing_refusal_worker_event_is_only_local_telemetry",
        "det_aggregation_refusal_retains_verified_votes_without_certificates",
        "det_prepare_context_uses_later_authenticated_qc_with_cached_valid_result",
        "det_ct3_successful_proposal_signature_is_durable_before_publication",
        "det_ct3_restore_authenticates_stored_successful_proposal_signature",
        "det_ct5_successful_prepare_signature_is_exact_durable_and_authenticated_on_restart",
        "det_ct3_unsigned_proposal_restart_recovers_original_admission_before_signing",
        "det_ct3_proposal_signing_rechecks_original_clock_after_backend_refusal",
        "det_ct3_genuine_matching_pqc_reproposes_without_fresh_clock_owner",
        "det_ct5_unsigned_prepare_reservation_restart_never_synthesizes_first_signature",
        "det_ct5_cached_execution_waits_for_stage_and_checks_actual_first_signing_time",
        "det_ct5_signer_resource_retry_rechecks_freshness_and_genuine_pqc_exempts",
        "det_prepare_context_restart_reservation_alone_is_uncertified",
    )
} | {
    AVAILABILITY_SIGNING + "manifest_retains_original_request",
    AVAILABILITY_SIGNING + "row_retains_completed_signatures",
}


def check_receipt(text: str, inventory: str, signing: bool = False, *, idle: bool = False) -> None:
    """Require every discovered case once, and bind each seed count to its own output."""
    names = TEST_LIST.findall(inventory)
    if idle:
        selected = {IDLE}.intersection(names)
        required = {IDLE}
    elif signing:
        selected = {name for name in names if SIGNING in name or AVAILABILITY_SIGNING in name}
        required = SIGNER_CONTROLS
    else:
        selected = {name for name in names if "sim::" in name}
        required = set(SWEEPS.values()) | REGRESSIONS | IGNORED
    ignored = set() if signing or idle else IGNORED
    errors = []
    if len(names) != len(set(names)) or not required <= selected:
        errors.append(f"duplicate discovery or missing controls {sorted(required - selected)}")
    terminals, valid = serial_test_terminals(text)
    running = list(TEST_RUNNING.finditer(text))
    summaries = list(TEST_COMPLETION.finditer(text))
    expected = (len(selected) - len(ignored), 0, len(ignored), 0, len(names) - len(selected))
    if not (
        valid and terminals and len(running) == len(summaries) == 1
        and len(re.findall(r"^test result:", text, re.M)) == 1
        and running[0].end() < terminals[0][2] and terminals[-1][3] < summaries[0].start()
        and int(running[0][1]) == len(selected) == len(terminals)
        and summaries[0][1] == "ok" and tuple(map(int, summaries[0].groups()[1:])) == expected
        and {name for name, *_ in terminals} == selected
        and all(status.split(",")[0] == ("ignored" if name in ignored else "ok")
                for name, status, *_ in terminals)
    ):
        errors.append("discovery, terminal results and libtest summary disagree")
    # With --show-output, the first successes section owns captured stdout.
    # The second lists every passed test, including those that printed nothing.
    sections = list(re.finditer(r"^successes:$", text, re.M))
    if not (terminals and summaries and len(sections) == 2
            and terminals[-1][3] < sections[0].start() < sections[1].start() < summaries[0].start()):
        errors.append("missing or misplaced libtest success sections")
    else:
        passed = selected - ignored
        listing = text[sections[1].end():summaries[0].start()].split()
        if len(listing) != len(passed) or set(listing) != passed:
            errors.append("success list disagrees with passed tests")
        owners = set()
        for header in re.finditer(r"^---- (\S+) stdout ----$", text, re.M):
            if (not sections[0].end() < header.start() < sections[1].start()
                    or header[1] not in passed or header[1] in owners):
                errors.append(f"unexpected captured output for {header[1]}")
            owners.add(header[1])
    if idle:
        marker = re.findall(
            r"^F22 100k: zero committed idle heights, bounded live state, signatures logged \d+$",
            text, re.M,
        )
        header = f"---- {IDLE} stdout ----"
        if not (len(marker) == 1 and text.count(header) == 1 and terminals and summaries
                and terminals[-1][3] < text.index(header) < text.index(marker[0]) < summaries[0].start()
                and f"{header}\n{marker[0]}\n" in text):
            errors.append("missing or misplaced 100,000-interval F22 observation")
    elif not signing:
        counts = captured_seed_counts(text)
        for label in sorted(counts.keys() | SWEEPS.keys()):
            if label not in SWEEPS or counts.get(label) != [(SWEEPS[label], 10_000, 0)]:
                errors.append(f"{label}={counts.get(label, [])}")
    if errors:
        raise SystemExit("incomplete Sumeragi evidence: " + ", ".join(errors))
    print(f"{expected[0]} tests passed, {expected[2]} ignored")
    if not signing and not idle:
        print(f"{len(counts)} sweeps, {sum(v[0][1] for v in counts.values())} seeds passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--inventory", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--signing", action="store_true")
    mode.add_argument("--idle", action="store_true")
    args = parser.parse_args()
    check_receipt(args.log.read_text(encoding="utf-8"), args.inventory.read_text(encoding="utf-8"),
                  args.signing, idle=args.idle)
