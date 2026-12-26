"""Exercise nightly Sumeragi reconciliation against libtest discovery and captured output."""

from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
try:
    import sumeragi_simulator_receipt as receipt
finally:
    sys.path.pop(0)


def transcript(signing=False, *, omit=None):
    """Use all registered sweeps plus a fixed control with a separate seed count."""
    sim = set(receipt.SWEEPS.values()) | receipt.IGNORED | receipt.REGRESSIONS
    sim.add("sim::tests::f35_sparse_local_work_regression_seeds")
    sim.discard(omit)
    signers = receipt.SIGNER_CONTROLS | {"machine::tests::signing::another_control"}
    signers.discard(omit)
    inventory = "".join(f"{name}: test\n" for name in sorted(sim | signers))
    selected = signers if signing else sim
    ignored = selected & receipt.IGNORED
    lines = [f"running {len(selected)} tests"]
    for name in sorted(selected):
        status = "ignored, heavy" if name in ignored else "ok"
        lines.append(f"test {name} ... {status}")
    lines.append("successes:")
    if not signing:
        for label, name in receipt.SWEEPS.items():
            lines.extend([f"---- {name} stdout ----", f"{label}: 10000 seeds passed, 0 failed"])
        lines.extend(["---- sim::tests::f35_sparse_local_work_regression_seeds stdout ----",
                      "F35 regressions: 4 seeds passed, 0 failed; heights 9"])
    lines.append("successes:")
    lines.extend(f"    {name}" for name in sorted(selected - ignored))
    lines.append(
        f"test result: ok. {len(selected - ignored)} passed; 0 failed; {len(ignored)} ignored; "
        f"0 measured; {len(sim | signers) - len(selected)} filtered out; finished in 0.76s"
    )
    return lines, inventory


@pytest.mark.parametrize("name", [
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
    "sim::tests::f01_demoted_successor_withholds_its_own_votes",
    "sim::world::clock_guard::tests::clock_guard_committed_parent_wait_retains_work_until_clock_recovery",
    "sim::world::clock_guard::tests::clock_guard_completed_payload_waits_after_build_latency_backstep",
    "sim::world::clock_guard::tests::clock_guard_fresh_proposal_waits_after_authored_queue_backstep",
    "sim::world::clock_guard::tests::det_ct1_world_retained_execution_rechecks_rewind_before_first_prepare",
    "sim::world::clock_guard::tests::det_ct5_world_retained_execution_rechecks_clock_at_first_prepare",
    "sim::world::clock_guard::tests::f33_hidden_prepareqc_due_work_block_commits_after_lag",
    "sim::tests::amx_final_payment::amx_final_payment_client_expiry_uses_the_certified_wall_epoch",
    "sim::tests::amx_final_payment::amx_final_payment_silent_participant_requires_actionable_abort",
    "sim::tests::amx_final_payment::amx_final_payment_certified_abort_delivery_rebuilds_after_relayer_restart",
    "machine::tests::signing::det_prepare_context_restart_reservation_alone_is_uncertified",
    "availability::artifact::tests::det_signing_refusal_manifest_retains_original_request",
    "availability::artifact::tests::det_signing_refusal_row_retains_completed_signatures",
])
def test_discovery_cannot_omit_required_regressions(name):
    signing = not name.startswith("sim::")
    lines, inventory = transcript(signing, omit=name)
    with pytest.raises(SystemExit, match=name):
        receipt.check_receipt("\n".join(lines), inventory, signing)


@pytest.mark.parametrize("signing", [False, True])
def test_nightly_success(signing, capsys):
    lines, inventory = transcript(signing)
    receipt.check_receipt("\n".join(lines), inventory, signing)
    output = capsys.readouterr().out
    assert ("420000" in output) == (not signing)
    workflow = (ROOT / ".github/workflows/nightly_sumeragi.yml").read_text()
    assert "sim:: --show-output" in workflow
    assert "machine::tests::signing:: availability::artifact::tests::det_signing_refusal_ --show-output" in workflow
    assert "sumeragi-signing.log --inventory sumeragi-inventory.txt --signing" in workflow
    assert "sim::tests::f22_idle_chain_100k_intervals" in workflow
    assert "sumeragi-idle.log --inventory sumeragi-inventory.txt --idle" in workflow


@pytest.mark.parametrize("fault", [None, "summary-only", "other-test", "missing-output",
                                   "duplicate", "outside", "ignored"])
def test_idle_requires_the_exact_heavy_case_and_its_observation(fault):
    name = "sim::tests::f22_idle_chain_100k_intervals"
    inventory = f"{name}: test\nsim::tests::report: test\n"
    lines = ["running 1 test", f"test {name} has been running for over 60 seconds",
             f"test {name} ... ok", "successes:", f"---- {name} stdout ----",
             "F22 100k: zero committed idle heights, bounded live state, signatures logged 71444",
             "successes:", f"    {name}",
             "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 1.0s"]
    if fault is None:
        receipt.check_receipt("\n".join(lines), inventory, idle=True)
        return
    if fault == "summary-only":
        lines = lines[-1:]
    elif fault == "other-test":
        lines[2] = "test sim::tests::report ... ok"
    elif fault == "missing-output":
        lines.pop(5)
    elif fault == "duplicate":
        lines.insert(5, lines[5])
    elif fault == "outside":
        lines.append(lines.pop(5))
    elif fault == "ignored":
        lines[2] = f"test {name} ... ignored"
    with pytest.raises(SystemExit, match="incomplete"):
        receipt.check_receipt("\n".join(lines), inventory, idle=True)


@pytest.mark.parametrize("fault", [
    "short", "failed", "duplicate", "missing", "unfinished", "substitute", "filtered",
    "extra-ignored", "ambiguous", "wrong-owner", "unknown", "missing-names",
    "missing-regression", "conflicting-terminal", "unexpected-skip", "extra-inventory",
    "duplicate-discovery", "duplicate-terminal", "orphan", "reordered", "before-run",
    "after-summary", "inside-listing", "duplicate-owner", "missing-success", "wrong-success",
])
def test_nightly_seed_receipt(fault):
    lines, inventory = transcript()
    target = lines.index("F38: 10000 seeds passed, 0 failed")
    regression = next(line for line in lines if "f01_seed7" in line)
    if fault == "short":
        lines[target] = "F38: 1 seeds passed, 0 failed"
    elif fault == "failed":
        lines[target] = "F38: 9999 seeds passed, 1 failed"
    elif fault == "duplicate":
        lines.insert(target, lines[target])
    elif fault == "missing":
        lines.pop(target)
    elif fault == "unfinished":
        lines.pop()
    elif fault == "substitute":
        lines[target] = "F37: 10000 seeds passed, 0 failed"
    elif fault == "filtered":
        lines[-1] = "test result: ok. 1 passed; 0 failed; 2 ignored; 0 measured; 6 filtered out; finished in 0.76s"
    elif fault == "extra-ignored":
        lines[-1] = lines[-1].replace("2 ignored", "3 ignored")
    elif fault == "ambiguous":
        lines.append(lines[-1])
    elif fault == "wrong-owner":
        lines[target - 1] = "---- sim::tests::f01_crashed_leaders stdout ----"
    elif fault == "unknown":
        lines.insert(target, "F40: 10000 seeds passed, 0 failed")
    elif fault == "missing-names":
        lines = [line for line in lines if "sim::" not in line]
    elif fault == "missing-regression":
        lines.remove(regression)
    elif fault == "conflicting-terminal":
        lines.insert(2, regression.replace("... ok", "... FAILED"))
    elif fault == "unexpected-skip":
        lines[lines.index(regression)] = regression.replace("... ok", "... ignored")
    elif fault == "extra-inventory":
        inventory += "sim::tests::missing: test\n"
    elif fault == "duplicate-discovery":
        inventory += inventory.splitlines()[0] + "\n"
    elif fault == "duplicate-terminal":
        lines[2] = lines[1]
    elif fault == "orphan":
        lines.insert(2, "FAILED")
    elif fault == "reordered":
        lines.append(lines.pop(2))
    elif fault in {"before-run", "after-summary", "inside-listing"}:
        block = lines[target - 1:target + 1]
        del lines[target - 1:target + 1]
        position = {"before-run": 0, "after-summary": len(lines), "inside-listing": len(lines) - 1}[fault]
        lines[position:position] = block
    elif fault == "duplicate-owner":
        lines.insert(target - 1, lines[target - 1])
    elif fault == "missing-success":
        lines.pop(-2)
    elif fault == "wrong-success":
        lines[-2] = lines[-3]
    with pytest.raises(SystemExit, match="incomplete"):
        receipt.check_receipt("\n".join(lines), inventory)


@pytest.mark.parametrize("control", [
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
    "det_ct5_signer_resource_retry_rechecks_freshness_and_genuine_pqc_exempts",
    "det_ct5_cached_execution_waits_for_stage_and_checks_actual_first_signing_time",
])
def test_partial_signer_run_cannot_pass(control):
    # Omit the case from discovery, terminals, successes and totals together.
    name = receipt.SIGNING + control
    lines, inventory = transcript(signing=True, omit=name)
    with pytest.raises(SystemExit, match=name):
        receipt.check_receipt("\n".join(lines), inventory, signing=True)


def test_discovered_signer_must_actually_run():
    lines, inventory = transcript(signing=True)
    lines.remove("test machine::tests::signing::another_control ... ok")
    with pytest.raises(SystemExit, match="incomplete"):
        receipt.check_receipt("\n".join(lines), inventory, signing=True)
