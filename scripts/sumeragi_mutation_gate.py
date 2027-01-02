#!/usr/bin/env python3
"""Sumeragi mutation gate: the meta-check of spec §13.4 for each implementation owner.

Purpose
    Every mutation of §13.4 exists in the crate only as a `cfg(sumeragi_mutation = "<ID>")`
    switch, compiled in when the crate feature `mutation-testing` is on and the environment
    variable `SUMERAGI_MUTATION=<ID>` is set (see `crates/iroha_sumeragi/build.rs`). For each
    mutation this script builds the owning library test executable once with Cargo's
    capture-only target runner, then invokes that original executable directly with
    the named deterministic controls,

    expecting a FAILURE, then (unless --fast) the mutation's randomized scenario(s) with
    SUMERAGI_SIM_SEEDS=200, again expecting a failure. It also runs the unmutated build once
    (every named test and every listed scenario), expecting success. `--lib` only skips the
    doctest pass; every named test is a unit test of the library.

    A mutation is
      killed_by_test           at least one of its named tests failed (the §13.4 requirement);
      killed_by_scenario_only  its named tests passed, a listed scenario failed;
      not_proven               the mutant failed, but no control that could kill it passed in the
                               unmutated baseline. A control that is already broken fails with
                               every mutation, so only tests that passed unmutated can kill;
      survived                 nothing failed;
      error                    build/execution failed, timed out, or a filter matched no
                               declared control. A process failure is not a mutation kill.

    The baseline runs beside the mutants, so kills are checked against it after both end. A
    mutation with declared causes needs every named control to pass unmutated; otherwise one
    failed control that passes unmutated is enough. Each such row lists its failed controls
    without a passing baseline result in `not_passing_unmutated`. --skip-baseline leaves kills
    unchecked, and the summary then reports the baseline as skipped.

    Deadlines classify execution as an error. After a deadline the runner waits for
    its owned child to exit naturally and retains the output without sending
    termination signals. A late completed result never counts as a mutation kill.
    Each step discovers its actual filtered test names first and accounts for every
    terminal result and the complete libtest summary. Discovery and execution share
    the original step deadline; ignored or incomplete controls cannot establish a kill.
    A named step is a mutation's exact selector tuple. Baselines run each distinct
    tuple once; baseline and mutant randomized steps run one distinct scenario each.
    For scenarios, --show-output supplies observed seed counts. A successful sweep must
    report the configured count in its own captured output. A failing sweep reports
    the first failing seed, or no totals if an assertion halted the sweep early.
    Cargo JSON identifies the exact owning libtest; every discovery/runtime must
    retain its original build executable identity and bytes before and after execution.
    A capture-only Cargo target runner records the owning package directory and
    whitelisted runtime/loader environment without executing tests. Every native
    phase then invokes the captured executable directly; it never re-enters Cargo.
    The compiler is selected by RUSTC, then CARGO_BUILD_RUSTC, then PATH rustc;
    the build pins that selection instead of inheriting Cargo build.rustc config.
    Its queried native host is the explicit target for baseline and mutants.
    This intentionally separates Cargo host/target units.
    Capture preparation shares the original build deadline; native phases retain
    the default stack. Cargo envelopes are interpreted only during the build.
    Qualified selectors require their exact full test path; leaf selectors require
    every exact final path segment in discovery. Cargo substring-selected extras
    remain fully accounted, but their failures cannot replace a declared control.
    These independent invocations retain the configured per-step deadlines, and any
    step error prevents the aggregate result from qualifying.
    The campaign observes the complete nonignored workspace manifest and branch
    before queueing work and after every owned child has closed naturally. Dirty
    source and detached CI checkouts are accepted when those observations agree.
    Cheap per-work-item checks reject branch drift, conflicts and unfinished Git
    operations without repeated full source hashes or new native deadlines.
    Any source observation error invalidates the entire report, even when every
    native mutation was killed. These boundary observations detect persistent
    drift; they are not a source seal or proof of Cargo input consumption.

    The table MUTATIONS mirrors §13.4 (MS*/ML* rows and the MX* rows of the simulator's toy AMX application, §11) plus ME*
    (the as-built rules E1-E7 of Appendix E, with their regression tests) and MR-* (revision-4
    rules with det_r4 tests).

    `--core` selects the Core unit-test owner in the test profile and
    `SUMERAGI_CORE_MUTATION`;
    `--daemon` selects the daemon unit-test owner and `SUMERAGI_DAEMON_MUTATION`.
    `--model` selects DataModel unit tests in the test profile and its separate `SUMERAGI_MODEL_MUTATION`.
    `--sdk` (public reads) and `--payment` (durable workflows) select separate
    owning libtests in the test profile. Each accepts only its registered
    `SUMERAGI_SDK_MUTATION` ids. `--deploy` uses `SUMERAGI_DEPLOY_MUTATION`.
    `--torii` selects Torii canonical-outcome custody unit tests in the test profile
    with `SUMERAGI_TORII_MUTATION`.
    `--norito` selects canonical decode-origin and JSON resource unit tests in the test profile
    with `SUMERAGI_NORITO_MUTATION`.
    `--p2p` selects receive-credit custody and signed hello tests in the test profile
    with `SUMERAGI_P2P_MUTATION`.
    Each test-only feature guards only its own crate, without mutating dependencies.

Prerequisites
    Python 3.9+ (stdlib only) and a working `cargo` for the workspace. Builds go to a dedicated
    target directory (default `<repo>/target/sumeragi-mutants`), one sub-directory per job
    (`job0`, `job1`, ...), so only this crate rebuilds between mutations and parallel jobs never
    share a build lock. Nothing outside that directory is written; the source tree is never
    modified.

Outputs
    <target-dir>/report.json   source observations, per-mutation results and a summary
    <target-dir>/logs/*.log    exact combined Cargo/native bytes of every step
    <target-dir>/logs/*.runtime.json  capture-only Cargo runner cwd/environment
    <target-dir>/logs/*.compiler.log  selected compiler native-host query
    <target-dir>/logs/*.artifact.json  emitted executable metadata, original identity/hash,
                               before/after checks and command/deadline for each phase

Exit status
    0 when the baseline passes and no mutation survived, errored or stayed not_proven; 1
    otherwise. With --strict
    (the literal §13.4 CI rule) a mutation killed only by its scenario also fails the gate.
    Strict runs require the unmutated baseline; --skip-baseline is a diagnostic option.

Examples
    scripts/sumeragi_mutation_gate.py --jobs 4
    scripts/sumeragi_mutation_gate.py --only MS2,MS27 --fast
    scripts/sumeragi_mutation_gate.py --list
    scripts/sumeragi_mutation_gate.py --core --strict --jobs 1
    scripts/sumeragi_mutation_gate.py --daemon --only HC93 --strict --jobs 1
    scripts/sumeragi_mutation_gate.py --torii --only TOR1 --strict --jobs 1
    scripts/sumeragi_mutation_gate.py --norito --strict --jobs 1
    scripts/sumeragi_mutation_gate.py --p2p --strict --jobs 1
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import queue
import re
import stat
import subprocess
import sys
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path


def _load_workspace_source_helper():
    """Load the exact sibling helper, independent of caller paths and caches."""
    path = Path(__file__).resolve().with_name("compute_workspace_source_manifest.py")
    spec = importlib.util.spec_from_file_location("sumeragi_workspace_source_manifest", path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load workspace source helper: {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_workspace_source = _load_workspace_source_helper()
workspace_source_git_state = _workspace_source.workspace_source_git_state
workspace_source_observation = _workspace_source.workspace_source_observation

REPO = Path(__file__).resolve().parent.parent
CRATE = "iroha_sumeragi"
CRATE_SRC = REPO / "crates" / CRATE / "src"
FEATURES = "mutation-testing,sim"

# Randomized scenarios of §13.3 (test functions in `sim::tests`).
SCENARIOS = {
    "f01": "sim::tests::f01_crashed_leaders",
    "f02": "sim::tests::f02_silent_proxy_tail",
    "f03": "sim::tests::f03_withholding_proxy_tail",
    "f04": "sim::tests::f04_silent_or_slow_set_a",
    "f05": "sim::tests::f05_equivocating_leader",
    "f06": "sim::tests::f06_vote_withholders",
    "f07": "sim::tests::f07_adversarial_tc_composition",
    "f08": "sim::tests::f08_split_brain",
    "f09": "sim::tests::f09_loss_dup_reorder",
    "f10": "sim::tests::f10_delay_spikes",
    "f11": "sim::tests::f11_partitions",
    "f12": "sim::tests::f12_clock_skew_drift",
    "f13": "sim::tests::f13_crash_restart_churn",
    "f14": "sim::tests::f14_whole_cluster_restart",
    "f15": "sim::tests::f15_slow_executors",
    "f16": "sim::tests::f16_validator_set_change",
    "f17": "sim::tests::f17_far_behind_joiner",
    "f18": "sim::tests::f18_floods",
    "f19": "sim::tests::f19_poison_payload",
    "f20": "sim::tests::f20_cross_instance_replay",
    "f21": "sim::tests::f21_divergent_executor",
    "f22": "sim::tests::f22_idle_chain",
    "f23": "sim::tests::f23_non_3f1_committees",
    "f24": "sim::tests::f24_record_corruption_and_loss",
    "f25": "sim::tests::f25_relay_tampering",
    "f26": "sim::tests::f26_byzantine_responders",
    "f27": "sim::tests::f27_storage_faults",
    "f28": "sim::tests::f28_key_rotation",
    "f29": "sim::tests::f29_cpu_flood",
    "f30": "sim::tests::f30_max_size_blocks",
    "f31": "sim::tests::f31_amx_two_phase_commit",
    "f32": "sim::tests::f32_cluster_restart_lock_or_cqc",
    "f33": "sim::tests::f33_hidden_pqc",
    "f34": "sim::tests::f34_late_entrants",
    "f35": "sim::tests::f35_local_queue_asymmetry",
    "f36": "sim::tests::f36_late_leaders",
    "f38": "sim::tests::f38_lane_next_to_global",
    "f39": "sim::tests::f39_clock_guard",
    "f41": "sim::tests::f41_early_builds_keep_the_exact_cadence",
    "exact-quorum": "sim::tests::exact_quorum_under_genuine_superset_attack",
    # F9 variant for ML5a: a vote blackout ending at GST (sim/mutation_group_2.rs).
    "f09r": "sim::mutation_group_2::f09r_vote_blackout_until_gst",
    # F32 with up to f proposers of the needed blocks kept down after the restart (ML10).
    "f32s": "sim::mutation_group_3::f32s_cluster_restart_without_proposers",
    # F21 with the O3 halt oracle: the divergent node must halt by ApplyDiverged (MS34).
    "f21h": "sim::mutation_group_1::f21_divergent_executor_halts",
}
SWEEPS = {
    **{f"F{i}": SCENARIOS[f"f{i:02}"] for i in range(1, 40) if i != 37},
    "F41": SCENARIOS["f41"],
    "exact-quorum": SCENARIOS["exact-quorum"],
    "F9r": SCENARIOS["f09r"],
    "F21+O3": SCENARIOS["f21h"],
    "F32s": SCENARIOS["f32s"],
}


@dataclass(frozen=True)
class ExpectedFailure:
    """One declared assertion, with an optional original worker and fixture join."""
    cause: str
    source: str
    worker_thread: str = ""
    join_source: str = ""
    join_message: str = ""


@dataclass(frozen=True)
class Mutation:
    id: str
    site: str
    tests: tuple
    scenarios: tuple
    causes: tuple = ()


def m(mid, site, tests, scenarios=(), *, causes=()):
    tests, causes = tuple(tests), tuple(causes)
    if causes:
        if len(causes) != len(tests) or len(set(tests)) != len(tests) or any("::" not in name for name in tests):
            raise ValueError("causal mutations require one exact expectation per qualified control")
        for expected in causes:
            if (not isinstance(expected, ExpectedFailure) or not expected.cause or not expected.source
                    or bool(expected.worker_thread) != bool(expected.join_source)
                    or bool(expected.worker_thread) != bool(expected.join_message)):
                raise ValueError("causal mutation expectation is incomplete")
    return Mutation(mid, site, tests, tuple(scenarios), causes)


# id, site and change, named deterministic test(s), randomized scenario(s) — mirrors §13.4.
MUTATIONS = [
    m("MS87", "Permit an exclusion witness older than the required PrepareQC",
      ["machine::tests::exclusion::det_s87_exclusion_must_cover_the_high_view"],
      causes=(ExpectedFailure("an earlier timeout cannot exclude a later PrepareQC",
          "crates/iroha_sumeragi/src/machine/tests/exclusion.rs"),)),
    m("ML44", "Keep fetching an unavailable high after verified exclusion",
      ["machine::tests::exclusion::det_l44_unavailable_high_yields_to_fresh_work"],
      causes=(ExpectedFailure("the first fetch retry must request fresh work with an exclusion witness",
          "crates/iroha_sumeragi/src/machine/tests/exclusion.rs"),)),
    m("ML39", "Omit the acknowledged first Prepare from the later durable record",
      ["machine::tests::handlers::first_prepare_survives_a_later_reservation_and_restart"],
      causes=(ExpectedFailure("dispatch must retain the first acknowledged Prepare",
          "crates/iroha_sumeragi/src/machine/tests/handlers.rs"),)),
    m("ML40", "Discard the first acknowledged Prepare during R4 replay recovery",
      ["machine::tests::handlers::first_prepare_survives_a_later_reservation_and_restart"],
      causes=(ExpectedFailure("restart must restore both exact local Prepare seeds",
          "crates/iroha_sumeragi/src/machine/tests/handlers.rs"),)),
    m("MS86", "Accept invalid historical Prepare evidence in a durable record",
      ["machine::tests::handlers::first_prepare_survives_a_later_reservation_and_restart"],
      causes=(ExpectedFailure("restart must reject invalid historical Prepare evidence",
          "crates/iroha_sumeragi/src/machine/tests/handlers.rs"),)),
    m("ML38", "Ignore peer Prepare votes for the latest durable collector",
      ["machine::tests::handlers::delayed_prepare_recovers_common_latest_without_restarting_a_holder"],
      causes=(ExpectedFailure("a common latest Prepare quorum must recover without restarting any holder",
          "crates/iroha_sumeragi/src/machine/tests/handlers.rs"),)),
    m("ML41", "Live holder omits the latest acknowledged Prepare for a restarted collector",
      ["machine::tests::handlers::mixed_restart_recovers_exact_newer_prepare_without_displacing_the_first"],
      causes=(ExpectedFailure("mixed restart must relay the exact newer durable Prepare",
          "crates/iroha_sumeragi/src/machine/tests/handlers.rs"),)),
    m("ML42", "Reserve a proposal after the original application publication changed",
      ["machine::tests::signing::superseded_authoring_rebuilds_before_reserving_the_view"],
      causes=(ExpectedFailure("superseded authoring must leave the view unreserved",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("ML43", "Idle a deferred nonempty build for the entire empty-payload interval",
      ["machine::tests::signing::superseded_authoring_rebuilds_before_reserving_the_view"],
      causes=(ExpectedFailure("deferred nonempty authoring must retry by the shorter build or payload interval",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("ML45", "Pacemaker::pace: charge only the time after proposal acceptance",
      ["sim::tests::det_l45_rotating_leaders_charge_build_time_once"],
      causes=(ExpectedFailure("rotating leaders must charge their build time once",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("ML46", "Pacemaker::lead: start the build without a guard ahead of its clock floor",
      ["pacemaker::tests::det_l46_the_build_starts_ahead_of_the_floor"], ["f41"],
      causes=(ExpectedFailure("a build must start a guard ahead of the longest recent one",
          "crates/iroha_sumeragi/src/pacemaker.rs"),)),
    m("ML47", "Pacemaker::exclude_wait: count the wait for the clock floor as build time",
      ["pacemaker::tests::det_l47_waiting_for_the_floor_is_not_build_time"],
      causes=(ExpectedFailure("a wait for the clock floor must not count as build time",
          "crates/iroha_sumeragi/src/pacemaker.rs"),)),
    m("MS79", "replace a live original-body proposal admission request on cadence ticks",
      ["machine::tests::signing::det_ct3_unsigned_proposal_restart_recovers_original_admission_before_signing"],
      causes=(ExpectedFailure("a live original-body admission request must survive cadence ticks without replacement",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("MS75", "omit original proposal clock admission at a delayed first signature",
      ["machine::tests::signing::det_ct3_proposal_signing_rechecks_original_clock_after_backend_refusal"],
      causes=(ExpectedFailure("a delayed first proposal signature must recheck the original timestamp against the current wall clock",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("MS76", "publish a successful proposal signature before its durable record",
      ["machine::tests::signing::det_ct3_successful_proposal_signature_is_durable_before_publication"],
      causes=(ExpectedFailure("a successful proposal signature must be durable before any proposal publication",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("MS77", "restore a checksummed fabricated successful proposal signature",
      ["machine::tests::signing::det_ct3_restore_authenticates_stored_successful_proposal_signature"],
      causes=(ExpectedFailure("a checksummed record with a forged successful proposal signature must fail closed",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("MS78", "sign an unsigned proposal reservation without reacquiring original admission",
      ["machine::tests::signing::det_ct3_unsigned_proposal_restart_recovers_original_admission_before_signing"],
      causes=(ExpectedFailure("an unsigned proposal reservation must reacquire original admission before its first signature",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("MS74", "omit CT1 rewind admission at the retained World first signature",
      ["sim::world::clock_guard::tests::det_ct1_world_retained_execution_rechecks_rewind_before_first_prepare"],
      causes=(ExpectedFailure("a retained World result must not sign after its actual wall clock rewinds beyond the original drift",
          "crates/iroha_sumeragi/src/sim/world/clock_guard/tests.rs"),)),
    m("MS71", "first Prepare signs without consulting its original application admission",
      ["machine::tests::signing::det_ct5_cached_execution_waits_for_stage_and_checks_actual_first_signing_time",
       "sim::world::clock_guard::tests::det_ct5_world_retained_execution_rechecks_clock_at_first_prepare"], [], causes=(
          ExpectedFailure("cached Valid cannot bypass first-Prepare freshness after stage delay",
              "crates/iroha_sumeragi/src/machine/tests/signing.rs"),
          ExpectedFailure("a retained World result must not sign after its actual wall clock advances",
              "crates/iroha_sumeragi/src/sim/world/clock_guard/tests.rs"))),
    m("MS72", "restore synthesizes a successful signature from an unsigned Prepare reservation",
      ["machine::tests::signing::det_ct5_unsigned_prepare_reservation_restart_never_synthesizes_first_signature"], [], causes=(ExpectedFailure("a durable unsigned reservation cannot synthesize a first Prepare without fresh source-bound execution or a genuine matching PQC",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("MS73", "restore accepts a checksummed fabricated successful Prepare signature",
      ["machine::tests::signing::det_ct5_successful_prepare_signature_is_exact_durable_and_authenticated_on_restart"], [], causes=(ExpectedFailure("a checksummed fabricated successful signature is not restart authority",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    # ---- safety rules (one mutation per rule of §7.1)
    m("MS1", "propose/restore: rule 0 skipped, a restarted leader builds a new block",
      ["det_s1_leader_restart_no_second_proposal"], ["f13"]),
    m("MS2", "try_prepare: condition 2 (sign-once on safety.prepare) deleted",
      ["det_s2_s27_prepare_once_across_restart"], ["f05"]),
    m("MS3", "advance_to keeps proposal and try_prepare ignores proposal.view",
      ["det_s3_no_prepare_for_old_view_proposal"], ["f10", "f33"]),
    m("MS4", "try_prepare/try_commit: timeout fence deleted",
      ["det_s4_fence_across_restart"], ["f07", "f13"]),
    m("MS5", "try_commit: high_pqc.view == view deleted",
      ["det_s5_no_commit_stale_qc"], ["f08"]),
    m("MS7", "on_qc 2a: high_pqc = c unconditionally",
      ["det_s7_lock_monotone"], ["f07"]),
    m("MS8", "sign_timeout: carries None instead of high_pqc",
      ["det_s8_timeout_carries_lock"], ["f08"]),
    m("MS9", "on_tick rebroadcast 1: re-signs the timeout with the current lock",
      ["det_s9_timeout_resend_exact"], ["f09", "f07"]),
    m("MS10a", "propose rule 2 always fresh and on_proposal checks TC proposals as fresh",
      ["det_s10a_tc_rule_forces_reproposal"], ["f08"]),
    m("MS10b", "on_proposal step 6: TC-rule branch deleted",
      ["det_s10b_voter_rejects_tc_violation"], ["f08"]),
    m("MS11", "form_tc: lowest-hq entries and the lowest non-None hq's PrepareQC",
      ["det_s11_tc_max_hq"], ["f07"]),
    m("MS12", "verify_tc: high_pqc.view == max(hq) deleted",
      ["det_s12_tc_verify_rejects_low_high_pqc"], ["f07"]),
    m("MS13", "quorum(n) returns 2f + 1",
      ["det_s13_quorum_n5"], ["f23"]),
    m("MS14", "verify_qc accepts popcount >= q - 1",
      ["det_s14_qc_popcount"], ["f03", "f18"]),
    m("MS15", "verify_qc callers pass the configuration of tip.height",
      ["det_s15_committee_of_height"], ["f16"]),
    m("MS16", "vote/prop/tmo preimages omit the instance id",
      ["det_s16_cross_instance_replay"], ["f20"]),
    m("MS17", "vote_preimage omits R",
      ["det_s17_result_bound"], ["f03"]),
    m("MS18", "on_proposal step 1: signature of any member of C_h accepted",
      ["det_s18_non_leader_proposal_dropped"], ["f18"]),
    m("MS19", "on_proposal steps 5-6: parent_qc/parent_hash/parent_result checks deleted",
      ["det_s19_wrong_parent_rejected"], ["f05"]),
    m("MS20", "actual received-row digest equality skipped (shape retained)",
      ["acquisition_rejects_corrupt_actual_row_before_counting_custody"], ["f26"]),
    m("MS20b", "acquisition/restoration independent source identity checks skipped",
      ["source_bound_storage_job_never_confuses_refusal_with_absence_or_rebinds_source"]),
    m("MS20c", "actual payload hash equality skipped (length retained)",
      ["signed_inconsistent_codeword_and_payload_commitments_are_rejected"]),
    m("MS20d", "reconstructed codeword row commitments skipped (shape retained)",
      ["signed_inconsistent_codeword_and_payload_commitments_are_rejected"]),
    m("MS20e", "complete re-encoded codeword row commitments skipped (shape retained)",
      ["stored_body_restoration_checks_actual_codeword_without_resigning_or_copying_payload",
       "signed_inconsistent_codeword_and_payload_commitments_are_rejected"]),
    m("MS20f", "rebuilt body copies its request's funded configuration outside the pool",
      ["availability::artifact::tests::rebuilt_body_shares_the_funded_configuration_of_its_request"],
      causes=(ExpectedFailure("MS20f a rebuilt body must share its request's funded configuration",
          "crates/iroha_sumeragi/src/availability/artifact.rs"),)),
    m("MS21", "commit_height: no verification for Status / parent_qc CommitQCs",
      ["det_s21_forged_commitqc_via_status", "det_s21_forged_commitqc_via_parent_qc"],
      ["f18"]),
    m("MS21b", "commit_height: no verification for a CommitQC from a Qc message",
      ["machine::tests::safety::det_s21_set_b_member_applies_only_a_verified_commitqc_message"],
      causes=(ExpectedFailure("a forged CommitQC commits nothing",
          "crates/iroha_sumeragi/src/machine/tests/safety.rs"),)),
    m("MS22", "sync: block_hash and parent-link checks deleted",
      ["det_s22_sync_forged_block"], ["f17"]),
    m("MS23", "try_prepare: vote routed before persist()",
      ["det_s23_crash_between_persist_and_durable"], ["f13"]),
    m("MS24", "fake driver: O2 barrier holds only Send/Broadcast",
      ["det_s24_local_cqc_not_exposed_before_durable_strong",
       "det_s24_o2_barrier_holds_every_effect"], ["f13"]),
    m("MS25", "persist: lock not copied into the record",
      ["det_s25_lock_persisted_with_commit"], ["f08"]),
    m("MS26", "sign_timeout: safety.timeout not recorded",
      ["det_s26_forget_timeout"], ["f13"]),
    m("MS27", "try_prepare: safety.prepare not recorded",
      ["det_s2_s27_prepare_once_across_restart"], ["f05"]),
    m("MS29", "propose: safety.proposal not recorded",
      ["det_s29_forget_proposal"], ["f13"]),
    m("MS30", "restore: high_pqc not restored from the record's lock",
      ["det_s30_lock_restored"], ["f08"]),
    m("MS31", "restore: Absent classified as R3",
      ["det_s31_deleted_record_abstains"], ["f24"]),
    m("MS31b", "restore R2: anchored at once from the local tip, no probe",
      ["det_s31b_record_and_store_lost"], ["f24"]),
    m("MS31c", "on_status: probes answered while unanchored or abstaining",
      ["det_s31c_abstaining_node_does_not_answer"], ["f24"]),
    m("MS31d", "on_status: every member Status counts as a probe reply",
      ["det_s31d_stale_status_is_not_a_reply"], ["f24", "f10"]),
    m("MS31e", "on_status step 1: echo signature not verified",
      ["det_s31e_echo_signature"], ["f24"]),
    m("MS31f", "F24 accepts recovery without the required halt for a corrupt record",
      ["sim::tests::det_s31f_f24_requires_the_corrupted_record_to_halt_on_restart"],
      causes=(ExpectedFailure("F24 must detect a missing corruption even when the other members progress",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("MS31g", "F24 accepts an intact record instead of an unanchored restart",
      ["sim::tests::det_s31g_f24_requires_unanchored_restart_after_record_deletion"],
      causes=(ExpectedFailure("F24 must detect an intact record at the deletion restart",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("MS31h", "F24 accepts progress with the deleted replica still offline",
      ["sim::tests::det_s31h_f24_requires_the_deleted_replica_to_recover"],
      causes=(ExpectedFailure("F24 must detect the missing restart of the deleted replica",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("MS32a", "restore R5: parent_commit_qc committed without verification",
      ["det_s32a_r5_forged_parent_qc"], ["f24", "f26"]),
    m("MS32b", "restore: R6 classified as R3",
      ["det_s32b_store_behind_record"], ["f27"]),
    m("MS32c", "pending_apply flush: parent-link check deleted",
      ["det_s32c_r5_block_not_extending_tip"], []),
    m("MS32d", "F24 accepts recovery without the required halt for a forged record parent",
      ["sim::tests::det_s32d_f24_requires_the_forged_parent_to_halt_on_restart"],
      causes=(ExpectedFailure("F24 must detect a missing parent forgery even when restart recovers the chain",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("MS32e", "F24 drops only one block regardless of the forged parent height",
      ["sim::tests::det_s32e_f24_restarts_from_the_forged_parent_at_r5"],
      causes=(ExpectedFailure("F24 must place the forged parent at R5 for seed 2",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("MS32f", "F24 exercises proposal signature corruption before parent recommit",
      ["sim::tests::det_s32f_f24_distinguishes_proposal_corruption_from_parent_recommit"],
      causes=(ExpectedFailure("F24 must reach R5 even if the victim signed a proposal",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("MS32g", "F24 checks the halt only at the end of the run",
      ["sim::tests::det_s32g_f24_rejects_a_halt_only_on_a_later_restart"],
      causes=(ExpectedFailure("F24 must reject a halt delayed until a second restart",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("MS32h", "F24 crashes the drawn member even when it has no durable parent to forge",
      ["sim::tests::det_s32h_f24_forges_an_existing_durable_parent"],
      causes=(ExpectedFailure("F24 must select a durable parent at seed 266",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("MS33a", "fake driver record store: one file per instance for all keys",
      ["det_s33_key_rotation_restart"], ["f28"]),
    m("MS33b", "enter_height: the first configured key signs regardless of membership",
      ["det_s33_key_rotation_restart"], ["f28"]),
    m("MS33c", "restore: keys classified against the pre-R5 tip (no composition)",
      ["det_s33_key_rotation_restart"], ["f28"]),
    m("MS33d", "fake driver record store: store-id comparison deleted",
      ["det_s33d_installation_log_rollback"], ["f24"]),
    m("MS34", "fake driver apply: commitment comparison skipped",
      ["det_s34_apply_divergence_halts_strong"], ["f21h"]),
    m("MS35", "on_manifest_rejected: unsigned carrier rejection times out the held proposal",
      ["det_s35_relay_tamper_no_evidence"], ["f25"]),
    m("MS36a", "on_executed step 3: certified mismatch handled like uncertified Invalid",
      ["det_s36_certified_mismatch_is_local"], ["f21"]),
    m("MS36b", "on_executed step 2: Failed handled like Invalid",
      ["det_s36_certified_mismatch_is_local"], ["f15"]),
    m("MS37", "on_qc step 1: safety-monitor branch deleted",
      ["det_s37_conflicting_commitqc_halts"], []),
    m("MS38", "on_vote: pooled without the signature check",
      ["det_s38_forged_votes_never_pooled"], ["f18"]),
    m("MS39", "verify_qc accepts more than q genuine signers",
      ["det_s39_qc_exact_signer_count"], ["exact-quorum"]),
    m("MS40", "verify_tc accepts more than q genuine timeout entries",
      ["det_s40_tc_exact_signer_count"], []),
    m("MS41", "form_qc emits certificates from more than q votes",
      ["det_s41_form_qc_exact_signer_count"], []),
    m("MS49", "native codec erases typed local decode resource refusals",
      ["scoped_decode_refusal_is_not_malformed_native_evidence",
       "codec_resource_errors_survive_lossless_norito_conversion"], []),
    m("MS50", "static byte-domain bounds become retryable local decode refusals",
      ["protocol_byte_lengths_are_terminal_codec_errors"], []),
    # The application clock guard of §4.5: the core's `Execute.certified` flag (MS51) and the
    # simulator's model of the node executor's CT1 (MS52, a fake-driver mutation; the
    # production guard is the planned Core case SC5).
    m("MS51", "request_exec: emits Execute{certified: false} for a block a held PrepareQC certifies",
      ["sim::world::clock_guard::tests::f33_hidden_prepareqc_due_work_block_commits_after_lag",
       "machine::tests::liveness::det_s51_execute_certified_flag",
       "machine::tests::liveness::det_s51_reproposal_q_certifies_without_matching_lock",
       "machine::tests::handlers::delayed_prepare_below_quorum_survives_empty_timeouts_and_nested_revelation"], ["f39"]),
    m("MS52", "fake driver executor: the application clock guard CT1 deleted",
      ["sim::world::clock_guard::tests::guard_rules_and_leads",
       "sim::world::clock_guard::tests::clock_guard_certified_time_within_two_drifts",
       "sim::world::clock_guard::tests::clock_guard_liveness_with_f_plus_one_slow_clocks"], ["f39"]),
    m("MS65", "simulated execution and first-Prepare admission: the stale due-work clock guard CT5 deleted",
      ["sim::world::clock_guard::tests::clock_guard_due_work_lower_bound_at_first_prepare"], ["f39"]),
    m("MS66", "fake driver executor: CT1 omits the allowed clock drift",
      ["sim::world::clock_guard::tests::clock_guard_accepts_exact_drift_allowance",
       "sim::world::clock_guard::tests::clock_guard_liveness_with_f_plus_one_slow_clocks"], ["f39"]),
    m("MS80", "request_exec: a held PrepareQC certifies every block at its height",
      ["machine::tests::liveness::det_s80_unrelated_lock_does_not_certify_execution"],
      causes=(ExpectedFailure("a held PrepareQC must certify the executed block, not merely its height",
          "crates/iroha_sumeragi/src/machine/tests/liveness.rs"),)),
    m("MS84", "QC constructor discards original prepaid charge or partial counter prefix on physical refusal",
      ["qc_custody::physical_tests::every_actual_qc_control_layout_refusal_retains_original_charge_prefix_and_same_source_retry"],
      causes=(ExpectedFailure("constructor refusal must retain every original charge and completed control",
          "crates/iroha_sumeragi/src/qc_custody/physical_tests.rs"),)),
    m("MS82", "Shared semantic QC accepts a same-wire replacement source control",
      ["qc_custody::tests::shared_qc_refuses_same_wire_replacement_and_different_source_span"],
      causes=(ExpectedFailure("shared QC retry must retain the exact original immutable source control",
          "crates/iroha_sumeragi/src/qc_custody/tests.rs"),)),
    m("MS83", "Shared semantic QC accepts a foreign-pool source control",
      ["qc_custody::tests::shared_qc_requires_leaf_and_control_to_share_the_exact_original_pool"],
      causes=(ExpectedFailure("shared QC source control must belong to the original byte pool",
          "crates/iroha_sumeragi/src/qc_custody/tests.rs"),)),
    m("MS81", "restore: accept a proposal reservation whose TC high-PQC certifies another block",
      ["machine::tests::recovery::det_s81_unsigned_proposal_restart_refuses_mismatched_high_pqc",
       "machine::tests::recovery::det_s81_signed_proposal_restart_refuses_mismatched_high_pqc"],
      causes=(ExpectedFailure("a restored proposal must name the block certified by its TC high-PQC before signing or execution",
          "crates/iroha_sumeragi/src/machine/tests/recovery.rs"),
          ExpectedFailure("a restored proposal must name the block certified by its TC high-PQC before signing or execution",
          "crates/iroha_sumeragi/src/machine/tests/recovery.rs"))),
    m("MQ1", "hybrid list check: a list longer than the signer set is accepted",
      ["pq::tests::pq_list_must_hold_exactly_one_signature_per_signer"],
      causes=(ExpectedFailure("a certificate's ML-DSA list must hold exactly one signature per signer",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MQ2", "hybrid list check: an absent ML-DSA list is accepted",
      ["pq::tests::pq_absent_list_is_refused_under_the_hybrid_suite"],
      causes=(ExpectedFailure("an absent ML-DSA list must be refused under the hybrid suite",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MQ3", "hybrid list check: a signature passes under any signer's key, not its position's",
      ["pq::tests::pq_list_is_bound_to_signer_positions"],
      causes=(ExpectedFailure("each ML-DSA signature must verify at its own signer position",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MQ4", "hybrid list check: signature i is checked under seat i's key, not signer s_i's",
      ["pq::tests::pq_list_uses_each_signers_own_seat_key"],
      causes=(ExpectedFailure("each ML-DSA signature must verify under its signer's seat key",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MQ5", "hybrid digest suffix: the ML-DSA signatures are omitted from the certificate digest",
      ["pq::tests::pq_digest_suffix_binds_every_signature"],
      causes=(ExpectedFailure("the certificate digest must bind every ML-DSA signature",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MQ6", "hybrid roster: a key shared by two seats is accepted",
      ["pq::tests::pq_roster_refuses_a_key_shared_by_two_seats"],
      causes=(ExpectedFailure("a roster must refuse an ML-DSA key shared by two seats",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MQ7", "hybrid QC: accept the BLS verdict without checking the ML-DSA list",
      ["pq::tests::hybrid_qc_requires_both_halves_at_the_authenticated_height"],
      causes=(ExpectedFailure("hybrid QC must reject a valid BLS aggregate with a corrupted ML-DSA half",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MQ8", "Paired QC formation omits the output aggregate check",
      ["pq::tests::formation_output::hybrid_qc_rechecks_aggregate_before_returning_the_pair"],
      causes=(ExpectedFailure("paired QC formation must refuse an incorrect local aggregate",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MQ9", "Paired TC formation omits the output aggregate check",
      ["pq::tests::formation_output::hybrid_tc_rechecks_aggregate_before_returning_the_pair"],
      causes=(ExpectedFailure("paired TC formation must refuse an incorrect local aggregate",
          "crates/iroha_sumeragi/src/pq/tests.rs"),)),
    m("MS67", "Prepare signer context: mistake a durable reservation for a certified value",
      ["machine::tests::signing::det_prepare_context_restart_reservation_alone_is_uncertified"],
      causes=(ExpectedFailure("a restarted durable Prepare reservation must not grant certified clock exemption",
          "crates/iroha_sumeragi/src/machine/tests/signing.rs"),)),
    m("MS68", "CT3 simulator builder: publish before the original canonical clock floor",
      ["sim::world::clock_guard::tests::clock_guard_committed_parent_wait_retains_work_until_clock_recovery"],
      causes=(ExpectedFailure("CT3 must retain original work without publishing before the parent and creation floors",
          "crates/iroha_sumeragi/src/sim/world/clock_guard/tests.rs"),)),
    m("MS69", "CT3 simulator builder: skip completed-payload clock recheck",
      ["sim::world::clock_guard::tests::clock_guard_completed_payload_waits_after_build_latency_backstep"],
      causes=(ExpectedFailure("CT3 must retain the original completed payload after a build-latency clock backstep",
          "crates/iroha_sumeragi/src/sim/world/clock_guard/tests.rs"),)),
    m("MS70", "CT3 simulator builder: sign a fresh proposal after its authored-queue clock backstep",
      ["sim::world::clock_guard::tests::clock_guard_fresh_proposal_waits_after_authored_queue_backstep"],
      causes=(ExpectedFailure("CT3 must not sign or publish a fresh proposal after an authored-queue clock backstep",
          "crates/iroha_sumeragi/src/sim/world/clock_guard/tests.rs"),)),
    m("MS85", "SR46 deleted: a verified own signature the safety record does not cover is ignored",
      ["machine::tests::safety::det_s85_rolled_back_record_halts_on_own_uncovered_qc",
       "machine::tests::safety::sr46_own_vote_and_status_certificate_halt_a_rolled_back_record"],
      ["f24"]),
    m("MS85b", "SR46 drop deleted: a message whose own-key claim does not verify is handed to its handler",
      ["machine::tests::safety::sr46_a_forged_own_claim_drops_the_whole_message"]),
    # ---- liveness rules
    m("ML1", "level returns start(h)", ["det_l1_levels_grow"], ["f15"]),
    m("ML2", "on_tick rebroadcast 1 deleted", ["det_l2_lost_timeout_resent"], ["f09"]),
    m("ML3", "try_prepare/try_commit: 'set A or stage >= 1' becomes 'set A'",
      ["det_l3_setb_joins_stage1"], ["f06"]),
    m("ML4", "stage-2 triggers (a) and (c) deleted", ["det_l4_stage2_timing"], ["f03"]),
    m("ML5a", "on_tick: vote retransmit deleted", ["det_l5_lost_vote_retransmitted_strong"],
      ["f09", "f09r"]),
    m("ML5b", "on_vote step 2 (PrepareQC answer) deleted",
      ["det_l5_lost_vote_retransmitted"], ["f09"]),
    m("ML6", "start-level decay branch deleted", ["det_l6_level_decays"], ["f15"]),
    m("ML7", "demoted_set returns the empty set", ["det_l7_demotion_golden"], ["f01"]),
    m("ML7b", "demoted_set_by: skip_is_evidence deleted (headers naming more than f members demote)",
      ["det_l7b_idle_heights_are_not_evidence", "det_l7b_idle_views_are_not_evidence",
       "idle_period_never_demotes_a_responsive_leader"]),
    m("ML8", "timeout_insert: join rule deleted", ["det_l8_join_f_plus_1"], ["f11"]),
    m("ML9", "persist: high_tc not copied", ["det_l9_restart_after_tc_entry"], ["f13", "f11"]),
    m("ML10", "on_proposal step 8: StoreBody omitted",
      ["det_l10_cluster_restart_lock_no_cqc_strong"], ["f32", "f32s"]),
    m("ML11", "on_block_request ignores heights <= tip.height",
      ["det_l11_pending_apply_after_peers_moved_on"], ["f16"]),
    m("ML12", "fake driver scheduler: FIFO ingress without O5 lanes",
      ["det_l12_tick_ahead_of_flood"], ["f29"]),
    m("ML48", "fake driver scheduler: begin a manifest verification across the tick deadline",
      ["sim::tests::det_l12_tick_ahead_of_flood"],
      causes=(ExpectedFailure("a queued signed manifest must preserve the 90 ms tick deadline",
          "crates/iroha_sumeragi/src/sim/tests.rs"),)),
    m("ML13", "fresh payload building suppressed after view 0",
      ["det_l13_late_views_build_nonempty_work"], ["f19"]),
    m("ML14", "fake builder ignores PayloadRejected", ["det_l14_poison_quarantined_strong"],
      ["f19"]),
    m("ML15", "Status at keepalive cadence only", ["det_l15_unsettled_status_rate"], ["f13", "f11"]),
    m("ML16", "initial_stage returns 0", ["det_l16_hint_from_parent_commitqc"], ["f06"]),
    m("ML17", "discard_exec keeps the exec entries", ["det_l17_hidden_pqc_reexecutes"], ["f33"]),
    m("ML18", "leader: views over permutation slots",
      ["det_l18_f_plus_1_distinct_leaders"], ["f01", "f06"]),
    m("ML19a", "request_proposal clause (a) deleted", ["det_l19_late_entrant_repush"], ["f34"]),
    m("ML19b", "on_status: late-entrant re-push deleted", ["det_l19_late_entrant_repush"], ["f34"]),
    m("ML19c", "on_status: proposal request after the rate limit",
      ["det_l19_late_entrant_repush"], ["f34"]),
    m("ML20", "commit_height step 1a deleted", ["det_l20_p_broadcasts_commitqc"], ["f09"]),
    m("ML21", "anchor: revision-3 t_tx term restored",
      ["det_r4_payload_ready_moves_no_timer", "det_l21_idle_work_wakes_without_heartbeat"], ["f35"]),
    m("ML22", "stage-1 trigger (a): Commit-phase clause deleted",
      ["det_l3_setb_joins_stage1"], ["f06"]),
    m("ML23", "commit: the committed block's pending execution dropped",
      ["det_l23_commit_before_own_execution"], ["f34"]),
    m("ML24", "request_proposal clause (b) deleted", ["det_l24_lost_proposal_copy"], ["f09"]),
    m("ML25", "sign_timeout/on_commit: raise on a timeout with a held proposal restored",
      ["det_l26_raise_only_on_slow_commit_or_exec"], ["f05"]),
    m("ML26", "on_proposal step 2: no early timeout on proven leader equivocation",
      ["det_l25_equivocating_leader_early_timeout"], ["f05"]),
    m("ML27", "discard_exec/commit_height: a pending execution records nothing",
      ["det_l27_pending_execution_counts"], ["f15"]),
    m("ML28", "record_exec keeps the last execution of the height, not the maximum",
      ["det_l28_exec_duration_is_the_height_maximum", "det_l26_raise_only_on_slow_commit_or_exec",
       "det_l27_pending_execution_counts"], ["f15"]),
    m("ML29", "commit_height: d_c measured from the anchor (E40)",
      ["det_l29_late_leader_does_not_raise"], ["f36"]),
    m("ML30", "commit_height: d_c measured from t_prop of any held proposal",
      ["det_l29_late_leader_does_not_raise"], ["f36"]),
    m("ML31", "validate_chain: omits the outer sync response allowance",
      ["det_l31_chain_parameters_leave_a_feasible_sync_frame_budget"], []),
    m("ML32", "process_sync_buffer: existing body wants never learn sync responders",
      ["det_l32_sync_enriches_restored_body_want",
       "f28_seed177_restored_empty_body_want_catches_up"], ["f28"]),
    m("ML33", "process_sync_buffer: a verified donor is excluded by saturated source history",
      ["det_l33_verified_sync_donor_survives_saturated_history"], []),
    m("ML34", "process_sync_buffer: rejected deferred donor cannot refresh the missing height",
      ["det_l34_deferred_sync_donor_failure_refetches_current_height"], []),
    m("ML35", "entry_bytes: charge the former header and skipped-leader allowance, not the canonical entry",
      ["det_l35_sync_buffer_charges_canonical_entry_bytes"], []),
    m("ML36", "simulator executor: defer an invalid time floor behind the local clock guard",
      ["f39_seed2572_invalid_time_floor_does_not_delay_clock_recovery"], ["f39"]),
    m("ML37", "on_manifest: authenticated current-round proposal hint is discarded",
      ["det_l37_manifest_requests_missing_proposal_without_payload_custody",
       "f09_seed2124_manifest_recovery_preserves_p99_bound"], ["f09"]),
    m("MS42", "original publication recovery does not halt the core",
      ["det_s42_original_publication_recovery_halts"], []),
    m("MS43", "signing domains omit epoch identity and complete context", ["det_s43_every_signature_binds_epoch_and_complete_context"], []),
    m("MS44", "ordinary lag-two scheduling installs a future epoch", ["det_s44_lag_two_cannot_install_next_epoch_early"], []),
    m("MS46", "header signatures omit application control", ["det_s46_control_witness_is_bound_by_header_hash_and_proposal_signature"], []),
    m("MS47", "real work invents an absent authenticated control response", ["det_s47_nonempty_work_waits_for_independent_control_and_preserves_original_payload"], []),
    m("MS48", "control response accepts another exact source", ["det_s48_control_response_requires_exact_request_epoch_view_and_parent_source"], []),
    m("MS53", "on_proposal: zero-payload signed-defect rejection omitted",
      ["empty_proposals_are_rejected_at_every_view"], []),
    m("MS54", "local signing refusal becomes a publishable and pooled signature",
      ["machine::tests::signing::det_signing_refusal_prepare_preserves_reservation_without_pooling",
       "machine::tests::signing::det_signing_refusal_commit_preserves_lock_without_pooling"],
      causes=(ExpectedFailure("assertion failed: votes(&out).is_empty()",
                  "crates/iroha_sumeragi/src/machine/tests/signing.rs"),
              ExpectedFailure("assertion failed: votes_of(&out, VoteKind::Commit).is_empty()",
                  "crates/iroha_sumeragi/src/machine/tests/signing.rs"))),
    m("MS55", "aggregation refusal becomes a locally trusted certificate",
      ["det_aggregation_refusal_retains_verified_votes_without_certificates"], []),
    m("MS56", "safety envelope accepts another signature suite or certified-result contract",
      ["det_s56_safety_record_refuses_other_protocol_identity"], []),
    m("MS57", "restore installs retained or nested certificates without current-suite verification",
      ["det_s57_restart_verifies_every_retained_certificate",
       "det_s57_recommit_refuses_unverified_retained_lock_before_advancing_tip"], []),
    m("MS58", "retained verified quorums are never retried after local aggregation refusal",
      ["det_aggregation_refusal_retains_verified_votes_without_certificates"], []),
    m("MS59", "RS16 authoring substitutes a signature for a local signing refusal",
      ["availability::artifact::tests::det_signing_refusal_manifest_retains_original_request",
       "availability::artifact::tests::det_signing_refusal_row_retains_completed_signatures"],
      causes=(ExpectedFailure("RS16 must retain the original signing refusal",
                              "crates/iroha_sumeragi/src/availability/artifact.rs"),) * 2),
    m("MS60", "reserved local signatures are never retried on the rebroadcast cadence",
      ["det_signing_refusal_proposal_preserves_reservation_without_publication",
       "det_signing_refusal_timeout_preserves_original_high_qc_on_retry"], []),
    m("MS61", "Status intake throttling consumes a failed probe Echo signing attempt",
      ["det_signing_refusal_echo_does_not_consume_rate_limit"], []),
    m("MS62", "an earlier successful Timeout suppresses retry of a refused current-view Timeout",
      ["det_signing_refusal_current_timeout_retries_with_prior_timeout_retained"], []),
    m("MS63", "a proposal signing retry consumes its reservation before the original body arrives",
      ["det_signing_retry_retains_restored_proposal_until_delayed_body_arrives"], []),
    m("MS64", "parent-only recommit waits for authority that the parent itself activates",
      ["det_s64_recommit_parent_only_record_authenticates_boundary_before_resuming",
       "det_s33_key_rotation_restart"], []),
    # ---- as-built rules of Appendix E (E1-E7) and their regression tests
    m("ME1", "on_status: rate-limited Status drops its fresh CommitQC (E1)",
      ["rate_limited_status_still_delivers_a_fresh_commit_qc"], ["f03"]),
    m("ME2", "restore_round: record inconsistent with the store not halted (E2)",
      ["resume_rejects_a_record_inconsistent_with_the_store"], ["f24"]),
    m("ME3", "sync: buffered entries above a gap kept (E3)",
      ["sync_refetches_a_gap_left_by_a_dropped_forged_prefix"], ["f17"]),
    m("ME4", "on_payload_ready: readiness during an outstanding build dropped (E4)",
      ["payload_ready_during_an_outstanding_build_ends_the_idle_wait"], ["f02"]),
    m("ME5", "unsettled: stage-2 clause deleted (E5)",
      ["stage_two_makes_a_node_unsettled"], ["f03"]),
    m("ME6", "on_block_applied: anchoring re-check deleted (E6)",
      ["anchoring_is_checked_when_the_next_configuration_is_known"], ["f24"]),
    m("ME7", "prune_probe: probe table cleared while C_{t'+2} is unknown (E7)",
      ["det_s31e_echo_signature"], ["f24"]),
    # ---- revision-4 rules with det_r4 tests
    m("MR-block-applied", "on_block_applied: height/header/hash checks deleted",
      ["det_r4_block_applied_checks"], []),
    m("MR-tc-locks-only", "on_qc: a TC's high_pqc runs all of step 2",
      ["det_r4_tc_high_pqc_locks_only"], ["f07"]),
    m("MR-exec-budget", "exec_budget depends on the level",
      ["det_r4_exec_budget_level_independent"], ["f15"]),
    m("MR-stage-resend", "raise_stage: retransmit schedule not restarted",
      ["det_r4_stage_entry_resend_restarts_schedule"], ["f03"]),
    m("MR-unverified-target", "unsettled: an unverified sync target counts",
      ["det_r4_unverified_target_never_unsettles"], ["f18"]),
    m("MR-sync-late", "on_sync_response: only the outstanding peer is heard",
      ["det_r4_sync_responses_from_requested_sources"], ["f17"]),
    m("MR-restore-commit", "restore_round: final try_commit deleted",
      ["det_r4_restore_recommits_identical"], ["f13"]),
    m("MR-probe-status", "status_message: probe nonce not carried",
      ["det_r4_probe_statuses_and_echoes", "det_s31_deleted_record_abstains"], ["f24"]),
    m("MR-request-asked", "request_proposal: asked not set (asks every call)",
      ["det_r4_request_proposal_conditions"], ["f34"]),
    m("MR-repush-recipients", "repush_on_request: recipient check deleted",
      ["det_r4_repush_only_to_recipients_once"], []),
    m("MR-advance-prune", "advance_to: reported keys not pruned",
      ["det_r4_advance_to_prunes_blocks_and_reported"], ["f18"]),
    m("MR-window-init", "Core::new: W fixed at 128 instead of Init.demotion_window",
      ["det_r4_demotion_window_from_init"], ["f01"]),
    m("MR-cert-lru", "cert cache: a hit is not refreshed (FIFO, not LRU)",
      ["det_r4_cert_cache_lru_cleared_on_entry"], []),
    m("MR-monitor-prev", "monitor: the tip.height - 1 branch deleted",
      ["det_r4_monitor_previous_height"], []),
    m("MR-fetch-cycle", "fetch: sources not cycled",
      ["det_r4_fetch_sources_cycle"], ["f26"]),
    m("MR-restart-leader", "restore_round: leader rules (propose) deleted",
      ["det_r4_restart_leader_rules"], ["f14"]),
    m("MR-nested-pqc", "on_timeout: nested PrepareQC cheap-rejected like a top-level one",
      ["det_r4_nested_pqc_timeout_counted", "det_s7_lock_monotone"], ["f07"]),
    m("MR-tc-last-view", "on_verified_tc: a TC of view u64::MAX stores high_tc and its lock before it is dropped",
      ["tc_of_the_last_view_is_dropped_whole"], []),
    m("MR-fresh-nonce", "fake driver: Init.nonce not fresh per start",
      ["det_r4_fresh_nonce_per_init"], ["f24"]),
    # ---- the toy AMX application of the simulator (§11, sim/amx.rs), oracle O-AMX
    m("MX1", "GlobalState::vote: one Yes decides Commit",
      ["det_amx_commit_needs_every_yes"], ["f31"]),
    m("MX2", "GlobalState::vote: Commit after the deadline",
      ["det_amx_no_commit_after_deadline"], ["f31"]),
    m("MX3", "GlobalState::expire: no deadline abort",
      ["det_amx_deadline_aborts_at_d_plus_1"], ["f31"]),
    m("MX4", "GlobalState::begin: a second Begin replaces the transaction",
      ["det_amx_second_begin_rejected"], ["f31"]),
    m("MX5", "GlobalState::vote: a vote counts without verifying its proof",
      ["det_amx_forged_vote_rejected"], ["f31"]),
    m("MX6", "DataspaceState::prepare: a second inclusion of x prepares again",
      ["det_amx_prepare_once"], ["f31"]),
    m("MX7", "DataspaceState::prepare: a held decision is ignored",
      ["det_amx_held_decision_votes_no"], ["f31"]),
    m("MX8", "DataspaceState::settle: a Yes escrow is applied whatever the decision",
      ["det_amx_settle_follows_decision"], ["f31"]),
    m("MX9", "DataspaceState::observe: a local timeout releases a Yes escrow",
      ["det_amx_no_release_without_abort_proof"], ["f31"]),
    m("MX10", "Tracker::context: the epoch need not contain the certified height",
      ["det_amx_tracker_epoch_window"], []),
    m("MX11", "Tracker::handoff: C_{J,e-1} is not kept",
      ["det_amx_handoff_keeps_previous_epoch"], []),
    m("MX12", "Tracker::verify: the result-preimage check deleted",
      ["det_amx_record_bound_to_result"], ["f31"]),
    m("MX13", "Relayer: omit authenticated Begin's actionable expiry work",
      ["sim::tests::amx_final_payment::amx_final_payment_silent_participant_requires_actionable_abort"],
      causes=(ExpectedFailure("healthy global root must resolve the due final obligation without unrelated height advancement",
          "crates/iroha_sumeragi/src/sim/tests/amx_final_payment.rs"),)),
    m("MX14", "GlobalState::vote: permit Commit at or after the signed time expiry",
      ["sim::amx::tests::det_amx_time_expiry_orders_last_yes_and_expire_identically"],
      causes=(ExpectedFailure("signed time expiry must dominate the last Yes at the exact boundary regardless of payload order",
          "crates/iroha_sumeragi/src/sim/amx/tests.rs"),)),
    m("MX16", "AMX replay: treat any previous-epoch certificate as a stale handoff",
      ["sim::amx::tests::det_amx_stale_handoff_requires_the_exact_authenticated_boundary"],
      causes=(ExpectedFailure("a previous-epoch certificate alone cannot prove a stale handoff",
          "crates/iroha_sumeragi/src/sim/amx/tests.rs"),)),
    m("MX15", "AMX carrier classification: omit Begin and Vote from stale-time admission",
      ["sim::amx::tests::det_amx_time_sensitive_carriers_refuse_stale_time_but_certified_replay_is_exempt"],
      causes=(ExpectedFailure("Begin and Vote carriers must enforce certified-time freshness alongside Expire",
          "crates/iroha_sumeragi/src/sim/amx/tests.rs"),)),
]

# Core-owned rules use the same strict harness classifier; no simulator hook can stand in
# for production State/custody admission. Opt in explicitly with --core.
# Ids HC900-HC999 are reserved for the S8 original-pool custody controls of the SCCP
# workstream; other Core owners use free ids below HC900 and continue from HC1000.
CORE_MUTATIONS = [
    m("HC1000", "Election counts foreign-suite candidates toward committee sizing",
      ["sumeragi::epoch_election::tests::election_ranks_only_the_incumbent_suite_before_committee_sizing"],
      causes=(ExpectedFailure("only incumbent-suite candidates count toward committee sizing",
          "crates/iroha_core/src/sumeragi/epoch_election/tests.rs"),)),
    m("HC1001", "Global staking admission ignores the incumbent voting suite",
      ["smartcontracts::isi::staking::tests::global_candidate_follows_the_authenticated_incumbent_signing_suite"],
      causes=(ExpectedFailure("admission must reject the foreign suite before peer lookup",
          "crates/iroha_core/src/smartcontracts/isi/staking_admission_tests.rs"),)),
    m("HC1002", "Accept a mixed validator suite in a partial DKG",
      ["beacon::tests::dkg_refuses_mixed_identity_suites_before_the_roster_is_complete"],
      causes=(ExpectedFailure("partial DKG must reject a foreign identity suite",
          "crates/iroha_core/src/beacon/tests.rs"),)),
    m("HC1014", "Replace a live voting order with a second parameter write",
      ["smartcontracts::isi::staking::tests::voting_upgrade_admits_bonded_candidates_without_changing_current_voters"],
      causes=(ExpectedFailure("a live voting order cannot be replaced",
          "crates/iroha_core/src/smartcontracts/isi/staking_admission_tests.rs"),)),
    m("HC1015", "Extend the voting upgrade allowance to a different beacon session",
      ["state::threshold_key_lifecycle_certificate_tests::oversized_upgrade_requires_the_exact_frozen_session"],
      causes=(ExpectedFailure("a foreign beacon session must not inherit the upgrade allowance",
          "crates/iroha_core/src/state.rs"),)),
    m("HC1110", "Admit any candidate key suite outside the committed list",
      ["smartcontracts::isi::staking::tests::a_key_outside_the_committed_list_follows_staking_admission"],
      causes=(ExpectedFailure("the key check must refuse what staking admission refuses",
          "crates/iroha_core/src/smartcontracts/isi/staking_admission_tests.rs"),)),
    m("HC1013", "Size a full ML-DSA beacon rotation as a BLS transcript",
      ["state::threshold_key_lifecycle_certificate_tests::lifecycle_transcript_allowance_follows_the_authorizing_suite"],
      causes=(ExpectedFailure("ML-DSA lifecycle must admit a full target transcript",
          "crates/iroha_core/src/state.rs"),)),
    m("HC816", "Kura accepts a visible marker after publication error without confirming durability",
      ["kura::tests::visible_marker_requires_successful_directory_sync_before_acknowledgement"],
      causes=(ExpectedFailure("a visible marker requires a second directory sync",
          "crates/iroha_core/src/kura/tests/13_manifests_and_fsync.rs"),)),
    m("HC1114", "Kura releases the block store before the appender owns the resident chain",
      ["kura::tests::durable_store_reader_never_runs_ahead_of_the_resident_chain"],
      causes=(ExpectedFailure("the durable store must stay closed until the appender owns the resident chain",
          "crates/iroha_core/src/kura/tests/20_append_reader_locks.rs"),)),
    m("HC1125", "Kura finishes the early body of another execution",
      ["kura::tests::early_body_of_another_execution_is_never_finished"],
      causes=(ExpectedFailure("a certificate must finish only the body of its own execution",
          "crates/iroha_core/src/kura/tests/24_early_body.rs"),)),
    m("HC1126", "Kura forgets a failed sync of an early body",
      ["kura::tests::a_failed_early_body_sync_refuses_every_later_append"],
      causes=(ExpectedFailure("an unconfirmed early body must refuse every later append",
          "crates/iroha_core/src/kura/tests/24_early_body.rs"),)),
    m("HC817", "Merge builder reserves a fresh lane frame's inputs but not its executed bytes",
      ["sumeragi::lanes::merge::tests::executed_wire_budget::bulky_lane_frames_merge_across_global_blocks_within_the_executed_wire_limit"],
      causes=(ExpectedFailure("every global block merging lane work executes within the executed-wire limit",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/executed_wire_budget.rs"),)),
    m("HC818", "Merge expansion bounds merged work by input count instead of input slots",
      ["sumeragi::lanes::merge::tests::executed_wire_budget::expansion_refuses_merged_bytes_beyond_the_block_input_slots"],
      causes=(ExpectedFailure("two bulky frames exceed the input slots of one global block",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/executed_wire_budget.rs"),)),
    m("HC819", "Native lane selection bounds a frame by inputs and lane bytes but not its merged slot cost",
      ["sumeragi::lanes::merge::tests::executed_wire_budget::native_lane_queue_bounds_a_frame_by_its_merged_slot_cost"],
      causes=(ExpectedFailure("a lane frame carries no more bytes than one global block merges",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/executed_wire_budget.rs"),)),
    m("HC820", "A fresh lane frame too large for any global block stalls its lane instead of merging without effect",
      ["sumeragi::lanes::merge::tests::executed_wire_budget::a_fresh_frame_too_large_for_any_global_block_is_merged_without_effect"],
      causes=(ExpectedFailure("an oversized frame does not stall its lane",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/executed_wire_budget.rs"),)),
    m("HC827", "Autoscale opens elastic lanes beyond the global execution ceiling",
      ["sumeragi::lanes::step::tests::scale_out_stops_at_the_global_execution_ceiling"],
      causes=(ExpectedFailure("scale-out never exceeds the global execution ceiling",
          "crates/iroha_core/src/sumeragi/lanes/step.rs"),)),
    m("HC1038", "Create lanes beyond the authenticated restore limit during retirement",
      ["sumeragi::lanes::step::tests::pending_retirement_consumes_a_record_until_the_last_hold_releases"],
      causes=(ExpectedFailure("retained lane records count against the authenticated restore limit",
          "crates/iroha_core/src/sumeragi/lanes/step.rs"),)),
    m("HC1020", "Lane reconcile keeps an incarnation whose id the successor policy lists under another role",
      ["sumeragi::lanes::merge::tests::opening_retirement::signed_reclassification_cannot_turn_a_fixed_committee_into_a_default_shard"],
      causes=(ExpectedFailure("a fixed incarnation cannot enter the default shard set",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/opening_retirement.rs"),)),
    m("HC1011", "Lane load sample counts lanes admitted at the carrier's own height instead of its routing anchor",
      ["sumeragi::lanes::step::sample_owner_tests::sample_finalizer_borrowed_lane_selection_preserves_boundaries_and_saturation"],
      causes=(ExpectedFailure("load samples must count the lanes admitted at the parent anchor",
          "crates/iroha_core/src/sumeragi/lanes/step/sample_owner_tests.rs"),)),
    m("HC1037", "Reuse a cached lane result without rechecking the original applied anchor",
      ["sumeragi::lanes::executor::native_decode_tests::cached_lane_verdict_requires_its_original_anchor_before_execution_or_preparation"],
      causes=(ExpectedFailure("a cached lane verdict cannot authorize a different applied anchor",
          "crates/iroha_core/src/sumeragi/lanes/executor/native_decode_tests.rs"),)),
    m("HC1012", "Live lane admission ignores a closing height committed after the worker started",
      ["sumeragi::lanes::executor::native_decode_tests::live_and_recovered_lane_admission_agree_at_committed_closing_anchor"],
      causes=(ExpectedFailure("a worker started before closure must reject the same closing anchor as a restarted worker",
          "crates/iroha_core/src/sumeragi/lanes/executor/native_decode_tests.rs",
          worker_thread="lane-closing-anchor",
          join_source="crates/iroha_core/src/sumeragi/lanes/executor/native_decode_tests.rs",
          join_message="closing-anchor worker: Any { .. }"),)),
    m("HC487", "Parent service binds an expanded execution header instead of the original signed proposal",
      ["sumeragi::lanes::merge::tests::parent_service_projection::parent_service_original_proposal_survives_actual_nonempty_lane_expansion"],
      causes=(ExpectedFailure("parent service must retain the original signed proposal through nonempty lane expansion",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/parent_service_projection.rs"),)),
    m("HC472", "Execution prefix physical refusal discards its original backing charge",
      ["sumeragi::certified_chain::execution_read::prefix_construction_tests::prefix_physical_refusal_retains_original_charge_and_retries_without_credit"],
      causes=(ExpectedFailure("prefix physical refusal must retain its exact original backing charge", "crates/iroha_core/src/sumeragi/certified_chain/execution_read/prefix_construction_tests.rs"),)),
    m("HC471", "Execution reader accepts a replacement backend, slot, hash or pool",
      ['sumeragi::certified_chain::execution_read::continuation_tests::execution_retry_rejects_replacement_pool_backend_and_expected_hash'],
      causes=(ExpectedFailure('execution retry must retain its original backend slot hash and finite pool', 'crates/iroha_core/src/sumeragi/certified_chain/execution_read/continuation_tests.rs'),)),
    m('HC469', 'Native raw frame physical refusal discards its original backing charge',
      ['kura::native_frame_continuation_tests::original_raw_frame_physical_refusal_retains_charge_and_retries_without_credit'],
      causes=(ExpectedFailure('raw-frame refusal must retain the exact original backing charge', 'crates/iroha_core/src/kura/native_frame_continuation_tests.rs'),)),
    m('HC470', 'Native raw frame retry accepts a replacement sidecar image',
      ['kura::native_frame_continuation_tests::original_raw_frame_retry_refuses_replaced_sidecar_before_backing_allocation'],
      causes=(ExpectedFailure('raw-frame retry must reject the original sidecar image substitution before body allocation', 'crates/iroha_core/src/kura/native_frame_continuation_tests.rs'),)),
    m("HC467", "Native carrier refusal discards its original prepared decoder and children",
      ["sumeragi::certified_chain::native_acquisition::tests::native_late_certificate_capacity_retains_same_decoder_children_and_original_retry", 'sumeragi::certified_chain::execution_read::continuation_tests::execution_late_certificate_refusal_retains_prepared_children_and_exact_cause'],
      causes=(ExpectedFailure("native late refusal must retain the original prepared decoder and child charges", "crates/iroha_core/src/sumeragi/certified_chain/native_acquisition/tests.rs"), ExpectedFailure('execution late refusal must retain the original prepared decoder and child charges', 'crates/iroha_core/src/sumeragi/certified_chain/execution_read/continuation_tests.rs'),)),
    m("HC468", "Native shell physical refusal drops its original retained charge",
      ["sumeragi::certified_chain::native_acquisition::tests::native_shell_actual_physical_refusal_keeps_original_charge_source_and_retry", 'sumeragi::certified_chain::execution_read::continuation_tests::execution_shell_physical_refusal_keeps_original_charge_and_single_wire_delivery'],
      causes=(ExpectedFailure("native shell refusal must retain the exact original shell charge", "crates/iroha_core/src/sumeragi/certified_chain/native_acquisition/tests.rs"), ExpectedFailure('execution shell refusal must retain the exact original shell charge', 'crates/iroha_core/src/sumeragi/certified_chain/execution_read/continuation_tests.rs'),)),

    m("HC464", "Producer parent-QC refusal discards original paid byte and control construction",
      ["sumeragi::certified_chain::state_certificate::parent_service_copy::tests::producer_copy_physical_byte_and_root_refusals_keep_original_charges_and_retry"],
      causes=(ExpectedFailure("producer copy refusal must retain original byte and control charges", "crates/iroha_core/src/sumeragi/certified_chain/state_certificate/parent_service_copy/tests.rs"),)),
    m("HC1121", "Producer parent verdict answers for another frame, authority, instance or scope",
      ["sumeragi::certified_chain::state_certificate::parent_service_attempt::relation_tests::a_parent_verdict_answers_for_no_other_frame_authority_instance_or_scope"],
      causes=(ExpectedFailure("a parent verdict must not answer for another frame of the same block",
          "crates/iroha_core/src/sumeragi/certified_chain/state_certificate/parent_service_attempt/relation_tests.rs"),)),

    m("HC465", "Parent-service signer refusal discards original charges and completed key prefix",
      ["sumeragi::certified_chain::state_certificate::parent_service_signers::tests::original_signer_late_capacity_retains_prefix_waiter_and_same_pool_retry"],
      causes=(ExpectedFailure("signer refusal must retain every original charge and completed key prefix",
          "crates/iroha_core/src/sumeragi/certified_chain/state_certificate/parent_service_signers/tests.rs"),)),
    m("HC466", "Parent-service signer output accepts replacement source, cut, proposal or order",
      ["sumeragi::certified_chain::state_certificate::parent_service_signers::tests::original_signer_lend_refuses_same_wire_source_pool_cut_and_selection_substitution"],
      causes=(ExpectedFailure("same-wire signer source substitution must refuse the retained original owner",
          "crates/iroha_core/src/sumeragi/certified_chain/state_certificate/parent_service_signers/tests.rs"),)),
    m("HC463", "Semantic QC replaces typed refusal with a generic capacity diagnostic",
      ["sumeragi::certified_chain::state_certificate::parent_service_qc::tests::semantic_qc_error_transport_retains_exact_original_capacity_and_allocator_fields"],
      causes=(ExpectedFailure("parent-service semantic QC must preserve the original capacity cause",
          "crates/iroha_core/src/sumeragi/certified_chain/state_certificate/parent_service_qc/tests.rs"),)),
    m("HC462", "Worker drops the original partial semantic QC on actual admission refusal",
      ["sumeragi::executor::parent_service_custody_tests::parent_service_semantic_qc_worker_keeps_partial_owner_and_exact_refusal_until_retry"],
      causes=(ExpectedFailure("semantic QC refusal must retain the original worker source and partial decoder",
          "crates/iroha_core/src/sumeragi/executor_parent_service_custody_tests.rs", worker_thread="sumeragi-publication-test", join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs", join_message="publication worker fixture: Any { .. }"),)),
    m("HC460", "Original decoded proposal accepts a different equal-wire parent-QC owner",
      ["sumeragi::executor::decoded_custody_tests::same_wire_parent_qc_substitution_preserving_actions_and_signatures_is_refused_at_both_boundaries"],
      causes=(ExpectedFailure("same-wire parent-QC substitution must fail original lend", "crates/iroha_core/src/sumeragi/executor_decoded_custody_tests.rs"),)),

    m("HC495", "SCCP value guard: accept a transition whose escrow and recorded backing changed differently",
      ["smartcontracts::isi::sccp::conservation::tests::unbalanced_transitions_are_refused"],
      causes=(ExpectedFailure("the value guard must refuse an escrow release that debits no liability",
          "crates/iroha_core/src/smartcontracts/isi/sccp/conservation.rs"),)),

    m("HC496", "SC25 SCCP forgery dedup: no new slashable signer is a duplicate before any record names the generation",
      ["smartcontracts::isi::sccp::forgery::execution::tests::unresolved_signers_record_their_generation_and_hold_once"],
      causes=(ExpectedFailure("SC25 a forgery signed only by unresolved members must record its generation",
          "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/execution/tests.rs"),)),

    m("HC461", "Parent-QC decode drops original typed refusal provenance",
      ["execution_attempt::prepared_parent_service_attempt_preserves_original_capacity_and_allocator_fields"],
      causes=(ExpectedFailure("parent-QC decode must retain its original capacity cause", "crates/iroha_core/src/execution_attempt.rs"),)),

    m("HC459", "Native action decode drops original typed refusal provenance",
      ["execution_attempt::prepared_penalty_action_attempt_retains_exact_capacity_and_allocator_causes"],
      causes=(ExpectedFailure("field 5 must preserve the exact original capacity cause", "crates/iroha_core/src/execution_attempt.rs"),)),

    m("HC458", "Original decoded proposal accepts another same-wire action owner",
      ["sumeragi::executor::decoded_custody_tests::same_wire_distinct_action_owner_is_refused_at_original_lend_and_validation_return"],
      causes=(ExpectedFailure("same-wire action substitution must fail original lend", "crates/iroha_core/src/sumeragi/executor_decoded_custody_tests.rs"),)),

    m("HC900", "S8 numeric index: accept a foreign allocation-charge ledger",
      ["smartcontracts::isi::staking::funded_numeric_tests::numeric_index_rejects_foreign_ledger_before_consuming_original_reservation"],
      causes=(ExpectedFailure("HC900 numeric index must reject a foreign charge ledger before allocating",
          "crates/iroha_core/src/smartcontracts/isi/staking_funded_numeric_tests.rs"),)),
    m("HC901", "S8 penalty ordering: sort canonical actions with stable-sort scratch",
      ["sumeragi::penalties::tests::canonical_action_order_deduplicates_without_allocator_scratch"],
      causes=(ExpectedFailure("HC901 canonical penalty sorting must not allocate stable-sort scratch",
          "crates/iroha_core/src/sumeragi/penalties.rs"),)),
    m("HC902", "S8 slash publication: omit the retained pending-unbond amount",
      ["state::output_publication::tests::slash_surface_binds_pending_amount_order_and_count_without_scratch"],
      causes=(ExpectedFailure("HC902 local slash publication must bind the exact pending-unbond amount",
          "crates/iroha_core/src/state/output_publication.rs"),)),
    m("HC903", "S8 L3 caller: copy the pending-unbond graph before original liability refusal",
      ["smartcontracts::isi::staking::tests::sccp_liable_unbond_keeps_exact_pending_request_and_both_balances"],
      causes=(ExpectedFailure("HC903 L3 caller must inspect original unbond graphs without copying before refusal",
          "crates/iroha_core/src/smartcontracts/isi/staking_sccp_liability_tests.rs"),)),
    m("HC904", "S8 borrowed slash binding: replace the original canonical tuple frame identity",
      ["smartcontracts::isi::asset::isi::borrowed_slash_binding_preserves_exact_canonical_frame_and_alignment"],
      causes=(ExpectedFailure("HC904 borrowed slash binding must preserve the exact original canonical frame",
          "crates/iroha_core/src/smartcontracts/isi/asset.rs"),)),
    m("HC905", "S8 SCCP event graph: substitute an equal-limit allocation pool",
      ["smartcontracts::isi::sccp::forgery::execution::event_graph::tests::event_graph_retains_exact_original_layouts_through_publication_and_last_reader"],
      causes=(ExpectedFailure("event graph retains the original pool",
          "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/execution/event_graph/tests.rs"),)),
    m("HC906", "S8 SCCP snapshot preflight: skip the offender-array committee bound",
      ["sumeragi::evidence::record::sccp_record::tests::offender_preflight_rejects_each_oversized_graph_before_nested_decode"],
      causes=(ExpectedFailure("oversized SCCP graph is refused before nested decode",
          "crates/iroha_core/src/sumeragi/evidence/sccp_record/tests.rs"),)),
    m("HC907", "S8 SCCP refusal: allocate a replacement instruction diagnostic",
      ["smartcontracts::isi::sccp::forgery::execution::tests::exact_local_refusal_survives_instruction_mapping_and_protocol_error_does_not_poison"],
      causes=(ExpectedFailure("local SCCP refusal cannot allocate a replacement diagnostic",
          "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/execution/tests.rs"),)),
    m("HC908", "S8 substitute a foreign pool for the slash exposure",
      ["smartcontracts::isi::staking::funded_numeric_tests::slash_exposure_preserves_original_capacity_and_physical_refusal_through_debit"],
      causes=(ExpectedFailure("HC908 slash exposure must defer on the original execution pool",
          "crates/iroha_core/src/smartcontracts/isi/staking_funded_numeric_tests.rs"),)),
    m("HC909", "S8 substitute a foreign pool when splitting a liable lot",
      ["smartcontracts::isi::staking::funded_numeric_tests::slash_lots_spends_whole_lots_inline_and_defers_a_split_on_the_original_pool"],
      causes=(ExpectedFailure("HC909 split debit must defer on the original execution pool",
          "crates/iroha_core/src/smartcontracts/isi/staking_funded_numeric_tests.rs"),)),
    m("HC910", "S8 penalty action backing: accept a foreign original reservation",
      ["sumeragi::penalties::funded_actions::tests::action_backing_rejects_foreign_reservation_before_allocation"],
      causes=(ExpectedFailure("HC910 funded action backing must reject a foreign reservation before allocating",
          "crates/iroha_core/src/sumeragi/penalties/funded_actions/tests.rs"),)),
    m("HC911", "S8 penalty actions: refund quantity custody before the retained action graph dies",
      ["sumeragi::penalties::funded_actions::tests::action_graph_retains_exact_layouts_pointers_and_original_pool_through_moves"],
      causes=(ExpectedFailure("HC911 funded actions must retain every original quantity allocation until graph destruction",
          "crates/iroha_core/src/sumeragi/penalties/funded_actions/tests.rs"),)),
    m("HC912", "S8 pending evidence selection: turn the original capture refusal into an empty successful batch",
      ["sumeragi::evidence::tests::observer_pool_is_charged_and_refusal_preserves_original_source"],
      causes=(ExpectedFailure("HC912 pending selection must preserve original capacity refusal and signed source",
          "crates/iroha_core/src/sumeragi/evidence/tests.rs"),)),
    m("HC913", "S8 pristine staking preparation: drop the exact funded actions before application",
      ["sumeragi::penalties::tests::sccp_penalty_later_sink_failure_rolls_back_slash_and_applied_marker"],
      causes=(ExpectedFailure("HC913 pristine effects must retain the exact funded actions through application",
          "crates/iroha_core/src/sumeragi/penalties/sccp_tests.rs"),)),
    m("HC914", "S8 pending evidence selection: abort the proposal on a retryable per-report refusal",
      ["sumeragi::evidence_history::lane::tests::local_proposer_keeps_earlier_selection_and_effects_when_later_report_retries", "sumeragi::evidence_history::lane::tests::native_lane_observer_proposes_only_original_authenticated_reports_after_local_retry"],
      causes=(ExpectedFailure("HC914 a retryable later report must not abort the proposal effects",
          "crates/iroha_core/src/sumeragi/evidence_history/lane/tests.rs"),
      ExpectedFailure("HC914 retryable original-pool exhaustion must not abort the proposal",
          "crates/iroha_core/src/sumeragi/evidence_history/lane/tests.rs"),)),
    m("HC915", "S8 effects boundary: keep a selection preparation refusal wrapped",
      ["sumeragi::penalties::tests::pending_selection_refusal_crosses_effects_boundary_as_bare_typed_preparation", "sumeragi::penalties::tests::selection_report_unwraps_only_preparation_refusals"],
      causes=(ExpectedFailure("HC915 a selection refusal must cross the effects boundary as its bare typed cause",
          "crates/iroha_core/src/sumeragi/penalties.rs"),
      ExpectedFailure("HC915 a preparation refusal crosses the eyre boundary unwrapped",
          "crates/iroha_core/src/sumeragi/penalties.rs"),)),
    m("HC916", "S8 penalty actions: accept an out-of-order evidence key past run-local duplicate suppression",
      ["sumeragi::penalties::funded_actions::tests::duplicate_suppression_reads_only_the_ordered_current_key_run"],
      causes=(ExpectedFailure("HC916 an out-of-order evidence key must not escape duplicate suppression",
          "crates/iroha_core/src/sumeragi/penalties/funded_actions/tests.rs"),)),
    m("HC917", "S8 proposal actions: replace original funded actions with an uncharged copy",
      ["sumeragi::penalties::funded_actions::tests::proposal_actions_share_original_graph_until_last_clone"],
      causes=(ExpectedFailure("HC917 proposal actions must retain original pool custody",
          "crates/iroha_core/src/sumeragi/penalties/funded_actions/tests.rs"),)),
    m("HC1041", "S8 penalty actions: reserve a slash for every registration sharing the peer",
      ["sumeragi::penalties::tests::penalty_demand_excludes_unrelated_registrations_of_the_same_peer"],
      causes=(ExpectedFailure("HC1041 unrelated registrations must not consume slash capacity",
          "crates/iroha_core/src/sumeragi/penalties.rs"),)),
    m("HC1046", "S8 penalty actions: hold a root registration liable at its exclusive deactivation height",
      ["sumeragi::penalties::tests::root_liability_includes_activation_and_excludes_the_deactivation_height"],
      causes=(ExpectedFailure("HC1046 root liability must use the half-open original tenure",
          "crates/iroha_core/src/sumeragi/penalties.rs"),)),
    m("HC1047", "S8 penalty actions: reserve a slash for a later activation on the original owner lane",
      ["sumeragi::penalties::tests::lane_liability_excludes_a_later_registration_of_the_peer_on_the_same_owner_lane"],
      causes=(ExpectedFailure("HC1047 a later activation on the owner lane must not consume slash capacity",
          "crates/iroha_core/src/sumeragi/penalties.rs"),)),
    m("HC1048", "S8 lane authority: charge parsed member keys to a substitute pool",
      ["query::native_receipts::lane_payload::authority::tests::selected_authority_matches_existing_creation_context_and_exact_original_credentials"],
      causes=(ExpectedFailure("HC1048 lane member keys must be charged to the original pool",
          "crates/iroha_core/src/query/native_receipts/lane_payload/authority/tests.rs"),)),
    m("HC1049", "S8 lane schedule: copy the funded configuration outside the original pool",
      ["sumeragi::runtime_availability::tests::historical_lane_schedule_shares_one_funded_configuration_through_its_last_reader"],
      causes=(ExpectedFailure("HC1049 a lane schedule must share its original funded configuration",
          "crates/iroha_core/src/sumeragi/runtime_availability/tests.rs"),)),
    m("HC918", "S8 evidence: proposal custody copies original evidence into an uncharged vector",
      ["sumeragi::evidence::tests::proposal_preserves_original_evidence_backing_and_refunds_after_last_clone"],
      causes=(ExpectedFailure("HC918 the proposal must retain its original evidence charges",
          "crates/iroha_core/src/sumeragi/evidence/tests.rs"),)),
    m("HC919", "S8 evidence: allow a separately decoded evidence owner with the same wire and pool",
      ["sumeragi::executor::decoded_custody_tests::original_evidence_owner_required_at_lend_and_validation_return"],
      causes=(ExpectedFailure("HC919 a separate evidence owner must fail original lend",
          "crates/iroha_core/src/sumeragi/executor_decoded_custody_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),
    m("HC920", "S8 evidence: erase the original evidence decoder refusal",
      ["execution_attempt::evidence_decode_retains_the_original_pool_or_physical_failure"],
      causes=(ExpectedFailure("HC920 retain the exact evidence capacity refusal",
          "crates/iroha_core/src/execution_attempt.rs"),)),
    m("HC921", "S8 evidence restore: allocate an uncharged diagnostic string",
      ["sumeragi::evidence::record::tests::closed_native_envelope_reorders_without_accepting_bare_or_unknown_material", "sumeragi::evidence::record::tests::retained_record_restore_keeps_resource_refusal_and_canonical_negative_priority"],
      causes=(ExpectedFailure("HC921 restore diagnostics must be fixed allocation-free errors",
          "crates/iroha_core/src/sumeragi/evidence/record/tests.rs"),
      ExpectedFailure("HC921 restore diagnostics must be fixed allocation-free errors",
          "crates/iroha_core/src/sumeragi/evidence/record/tests.rs"),)),
    m("HC922", "S8 evidence restore: bypass the original pair comparison pool",
      ["sumeragi::evidence::codec_tests::persisted_root_decode_refusal_retains_original_validation_cut_for_retry"],
      causes=(ExpectedFailure("HC922 persisted comparison must preserve the first original pool refusal: Ok(())",
          "crates/iroha_core/src/sumeragi/evidence/codec_tests.rs"),)),
    m("HC990", "S8 observation: accept a pending evidence frame funded by a foreign pool",
      ["sumeragi::evidence::tests::observation_retains_the_exact_original_wire_through_pending_custody"],
      causes=(ExpectedFailure("HC990 a foreign frame must not enter original pending evidence custody",
          "crates/iroha_core/src/sumeragi/evidence/tests.rs"),)),
    m("HC991", "S8 lane observation: retain a redundant authenticated frame after a committed signer replay",
      ["sumeragi::evidence_history::lane::tests::lane_replay_fences_cover_alternate_signed_proofs_of_the_same_vote_slot"],
      causes=(ExpectedFailure("HC991 a committed lane signer replay must release the original pending frame",
          "crates/iroha_core/src/sumeragi/evidence_history/lane/tests.rs"),)),
    m("HC992", "S8 evidence restore: substitute a fresh pool for both World maps",
      ["sumeragi::evidence::record::tests::evidence_storage_restore_requires_original_pool_before_either_map"],
      causes=(ExpectedFailure("HC992 evidence maps must refuse before using a foreign storage pool",
          "crates/iroha_core/src/sumeragi/evidence/record/tests.rs"),)),
    m("HC993", "S8 terminal evidence: drop the original World refusal with the transaction",
      ["sumeragi::penalties::tests::evidence_marker_storage_refusal_survives_child_discard_and_retries_once"],
      causes=(ExpectedFailure("HC993 a refused evidence edit must keep the original World refusal",
          "crates/iroha_core/src/sumeragi/penalties.rs"),)),
    m("HC994", "S8 native evidence: accept an unrelated predecessor for a terminal marker",
      ["sumeragi::evidence::lifecycle_tests::applied_native_evidence_requires_the_exact_pending_preimage"],
      causes=(ExpectedFailure("HC994 a terminal marker must retain the exact original pending preimage",
          "crates/iroha_core/src/sumeragi/evidence/lifecycle_tests.rs"),)),
    m("HC995", "S8 pending evidence: refund a retained proof before unlocking",
      ["sumeragi::evidence::tests::pending_evidence_refunds_wait_for_prune_and_capture_unlock"],
      causes=(ExpectedFailure("HC995 original evidence refunds must wait for pending unlock",
          "crates/iroha_core/src/sumeragi/evidence/tests.rs"),)),
    m("HC998", "S8 native evidence: retain an applied row after mandatory pruning",
      ["sumeragi::evidence::lifecycle_tests::pruned_native_preimage_authenticates_the_original_carrier_and_terminal_height"],
      causes=(ExpectedFailure("HC998 a restored terminal row must be absent at its first prune height",
          "crates/iroha_core/src/sumeragi/evidence/lifecycle_tests.rs"),)),
    m("HC999", "S8 lane evidence: pin obsolete admission custody across an empty successor",
      ["sumeragi::evidence_history::lane::tests::empty_successor_releases_obsolete_lane_admission_after_publication"],
      causes=(ExpectedFailure("HC999 empty successor must refund obsolete evidence custody",
          "crates/iroha_core/src/sumeragi/evidence_history/lane/tests.rs"),)),
    m("HC923", "S8 root evidence: use a foreign pool for the demotion interval",
      ["sumeragi::evidence_history::tests::root_demotion_headers_retain_original_slots_before_history_and_retry"],
      causes=(ExpectedFailure("HC923 demotion slots must refuse on the original execution pool before history reads",
          "crates/iroha_core/src/sumeragi/evidence_history/tests.rs"),)),
    m("HC924", "S8 slash application: substitute a foreign execution pool for live share rows",
      ["smartcontracts::isi::staking::tests::slash_row_array_uses_only_live_rows_and_preserves_original_refusals"],
      causes=(ExpectedFailure("HC924 slash rows must defer on the original execution pool",
          "crates/iroha_core/src/smartcontracts/isi/staking_index_demand_tests.rs"),)),
    m("HC925", "S8 evidence restore: charge an impossible byte array before enforcing the native cap",
      ["sumeragi::evidence::record::tests::native_restore_checks_frame_limit_before_proof_allocation"],
      causes=(ExpectedFailure("HC925 oversized evidence must fail before decoder and pool admission",
          "crates/iroha_core/src/sumeragi/evidence/record/tests.rs"),)),
    m("HC926", "snapshot index: fund the State/World index from a substituted pool",
      ["state::deserialize::snapshot_map_tests::snapshot_index_retains_exact_original_layout_and_borrows_keys_through_moves"],
      causes=(ExpectedFailure("snapshot index retains the captured original pool",
          "crates/iroha_core/src/state/deserialize_snapshot_map_tests.rs"),)),
    m("HC927", "snapshot evidence: accept any bytes instead of the streaming canonical comparison",
      ["state::deserialize::snapshot_map_tests::snapshot_comparison_streams_hash_keys_and_nested_values_without_scratch"],
      causes=(ExpectedFailure("snapshot comparison rejects changed canonical bytes",
          "crates/iroha_core/src/state/deserialize_snapshot_map_tests.rs"),)),
    m("HC928", "snapshot index: classify an active decode-resource refusal as snapshot syntax",
      ["state::deserialize::snapshot_map_tests::snapshot_index_defers_active_decode_refusal_without_labelling_it_evidence"],
      causes=(ExpectedFailure("an active decode refusal while indexing State is a local restore deferral",
          "crates/iroha_core/src/state/deserialize_snapshot_map_tests.rs"),)),
    m("HC929", "snapshot index: size the index from the input entry count instead of the schema",
      ["state::deserialize::snapshot_map_tests::snapshot_index_is_sized_by_its_schema_not_the_input_entry_count"],
      causes=(ExpectedFailure("an object larger than its schema is malformed, never a local index refusal",
          "crates/iroha_core/src/state/deserialize_snapshot_map_tests.rs"),)),
    m("HC930", "World decoder: skip the admitted field-order check",
      ["state::deserialize::snapshot_map_tests::admitted_world_decoder_rejects_reordered_missing_and_unknown_fields_itself"],
      causes=(ExpectedFailure("the World decoder itself must reject noncanonical admitted fields",
          "crates/iroha_core/src/state/deserialize_snapshot_map_tests.rs"),)),
    m("HC931", "S8 substitute a foreign pool when growing staged slash observations",
      ["state::public_lane_slash_observability_staging_tests::slash_observations_admit_original_growth_before_infallible_ordered_append"],
      causes=(ExpectedFailure("HC931 slash observation growth must defer on the original execution pool",
          "crates/iroha_core/src/state.rs"),)),
    m("HC932", "S8 admit an authentic beacon share from a different transport sender",
      ["sumeragi::epoch_beacon::producer::tests::every_partial_requires_the_exact_sender_in_the_original_epoch"],
      causes=(ExpectedFailure("HC932 a valid share must come from its exact authenticated seat",
          "crates/iroha_core/src/sumeragi/epoch_beacon/producer/tests.rs"),)),
    m("HC940", "S8 pairing: replace an original physical committee allocator refusal with an admission error",
      ["sumeragi::crypto::funded::tests::physical_pairing_refusal_keeps_original_cause_and_source"],
      causes=(ExpectedFailure("HC940 physical pairing refusal must retain its original allocator cause and exact layout",
          "crates/iroha_core/src/sumeragi/crypto/funded/tests.rs"),)),
    m("HC941", "S8 forgery pairing: classify physical allocation failure as a bad signature",
      ["smartcontracts::isi::sccp::forgery::tests::local_refusal_and_stop_never_become_protocol_verdicts_or_leak_budget"],
      causes=(ExpectedFailure("HC941 forgery pairing allocator refusal must remain local with its original cause",
          "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/tests.rs"),)),
    m("HC942", "S8 native certificate pairing: classify physical allocation failure as invalid original data",
      ["smartcontracts::isi::sccp::read::native::tests::native_certificate_crypto_refusal_keeps_exact_original_pool_and_source"],
      causes=(ExpectedFailure("HC942 native certificate pairing allocator refusal must preserve its original physical cause",
          "crates/iroha_core/src/smartcontracts/isi/sccp/read/native/tests.rs"),)),
    m("HC951", "S8 prefix restore: discard the admitted frame slot on later result refusal",
      ["sumeragi::certified_chain::tests::prefix_tests::admitted_prepared_prefix_refusal_retains_metadata_slots_and_original_release"],
      causes=(ExpectedFailure("HC951 admitted prefix refusal must retain its original frame slot",
          "crates/iroha_core/src/sumeragi/certified_chain/prefix_tests.rs"),)),
    m("HC952", "S8 prefix restore: substitute a foreign pool after the original frame refusal",
      ["sumeragi::certified_chain::tests::prefix_tests::admitted_frame_refusal_rejects_foreign_pool_and_replacement_source_before_retry"],
      causes=(ExpectedFailure("HC952 admitted frame retry must reject a foreign original pool before allocating",
          "crates/iroha_core/src/sumeragi/certified_chain/prefix_tests.rs"),)),
    m("HC953", "S8 prefix authority: reuse a stale native configuration after same-epoch parameter activation",
      ["sumeragi::certified_chain::tests::prefix_tests::admitted_prefix_rebuilds_funded_configuration_for_same_epoch_parameter_change"],
      causes=(ExpectedFailure("HC953 same-epoch parameter activation must verify with the active native configuration",
          "crates/iroha_core/src/sumeragi/certified_chain/prefix_tests.rs"),)),
    m("HC954", "S8 admitted frame: erase the original physical allocator refusal",
      ["sumeragi::certified_chain::admitted_slot_allocator_refusal_keeps_original_physical_cause"],
      causes=(ExpectedFailure("HC954 admitted frame allocator refusal retains its original physical cause",
          "crates/iroha_core/src/sumeragi/certified_chain.rs"),)),
    m("HC955", "S8 prefix advance: accept completed metadata from a foreign allocation pool",
      ["sumeragi::certified_chain::artifacts::tests::admitted_prefix_rejects_foreign_completed_metadata_before_frame_allocation"],
      causes=(ExpectedFailure("HC955 prefix advancement rejects foreign metadata before allocating",
          "crates/iroha_core/src/sumeragi/certified_chain/artifacts/tests.rs"),)),
    m("HC956", "S8 keep obsolete evidence reads until after parent capture",
      ["sumeragi::evidence::admission::tests::due_penalty_retires_obsolete_admission_before_funding_parent_snapshot"],
      causes=(ExpectedFailure("HC956 due penalty must reclaim obsolete admission custody before parent capture",
          "crates/iroha_core/src/sumeragi/evidence/admission/tests.rs"),)),
    m("HC957", "S8 prefix restore: drop the new funded authority on later scratch refusal",
      ["sumeragi::certified_chain::tests::prefix_tests::admitted_parameter_change_retains_pending_authority_across_later_scratch_refusal"],
      causes=(ExpectedFailure("HC957 later scratch refusal must retain the original pending authority without satisfying its own release wait",
          "crates/iroha_core/src/sumeragi/certified_chain/prefix_tests.rs"),)),
    m("HC958", "S8 prefix authority: substitute an equal-limit allocation pool",
      ["sumeragi::certified_chain::funded_authority::prefix::tests::exact_prefix_authority_retains_material_config_and_pairing_through_last_reader"],
      causes=(ExpectedFailure("HC958 prefix authority is charged to the captured original pool",
          "crates/iroha_core/src/sumeragi/certified_chain/funded_authority/prefix/tests.rs"),)),
    m("HC959", "S8 RS16 scratch: substitute an equal-limit allocation pool",
      ["sumeragi::certified_chain::funded_availability::tests::funded_availability_keeps_canonical_relations_admission_order_and_original_release"],
      causes=(ExpectedFailure("HC959 RS16 scratch is charged to the captured original pool",
          "crates/iroha_core/src/sumeragi/certified_chain/funded_availability/tests.rs"),)),
    m("HC960", "S8 canonical certificate metadata: substitute an equal-limit allocation pool",
      ["sumeragi::certified_chain::artifacts::metadata::tests::metadata_retains_exact_original_graph_through_moves_sharing_and_last_reader"],
      causes=(ExpectedFailure("HC960 canonical metadata retains the original pool",
          "crates/iroha_core/src/sumeragi/certified_chain/artifacts/metadata/tests.rs"),)),
    m("HC961", "S8 native certificate metadata decoder: use ordinary layout-aware decode instead of canonical decode",
      ["sumeragi::certified_chain::artifacts::metadata::tests::metadata_accepts_only_the_exact_canonical_frame_of_its_value"],
      causes=(ExpectedFailure("HC961 metadata accepts only the exact canonical frame of its decoded value",
          "crates/iroha_core/src/sumeragi/certified_chain/artifacts/metadata/tests.rs"),)),
    m("HC962", "S8 admitted frame: reject a different retained carrier or scope as invalid history",
      ["sumeragi::certified_chain::tests::prefix_tests::admitted_frame_refusal_rejects_foreign_pool_and_replacement_source_before_retry"],
      causes=(ExpectedFailure("HC962 a retained carrier mismatch is local custody, never a history verdict",
          "crates/iroha_core/src/sumeragi/certified_chain/prefix_tests.rs"),)),
    m("HC963", "S8 one-shot prefix push: fund successor authority/RS16 scratch without a retained owner",
      ["sumeragi::certified_chain::tests::prefix_tests::one_shot_admitted_push_funds_no_owner_that_could_release_its_own_wait"],
      causes=(ExpectedFailure("HC963 one-shot pushes admit no successor owner from the original pool",
          "crates/iroha_core/src/sumeragi/certified_chain/prefix_tests.rs"),)),
    m("HC964", "S8 one-shot admitted push: admit receipt and result slots separately",
      ["sumeragi::certified_chain::tests::prefix_tests::one_shot_admitted_push_admits_both_slots_before_a_refusal_can_release_itself"],
      causes=(ExpectedFailure("HC964 one-shot admitted push cannot satisfy its own release wait",
          "crates/iroha_core/src/sumeragi/certified_chain/prefix_tests.rs"),)),
    m("HC965", "S8 prefix initialization: bind pool and genesis only after the first admission",
      ["sumeragi::certified_chain::tests::prefix_tests::admitted_initialization_binds_original_pool_and_genesis_before_first_admission"],
      causes=(ExpectedFailure("HC965 retained initialization binds its original pool before the first admission",
          "crates/iroha_core/src/sumeragi/certified_chain/prefix_tests.rs"),)),
    m("HC966", "S8 SCCP execution/proposer: discard the original physical pairing cause",
      ["smartcontracts::isi::sccp::forgery::execution::tests::physical_pairing_refusal_is_moved_once_without_allocating_or_publishing",
       "state::output_capacity::producer::tests::sccp_forgery::signed_forgery_physical_pairing_refusal_survives_discard_and_retries_same_source",
       "sumeragi::payload::forgery_tests::physical_pairing_refusal_preserves_selected_input_and_publication_cause"],
      causes=(ExpectedFailure("HC966 SCCP execution must retain the original physical pairing cause",
          "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/execution/tests.rs"),
          ExpectedFailure("HC966 signed SCCP output must retain the original physical pairing cause",
          "crates/iroha_core/src/state/output_sccp_forgery_tests.rs"),
          ExpectedFailure("HC966 SCCP proposer must retain the original physical pairing cause",
          "crates/iroha_core/src/sumeragi/payload/forgery_tests.rs"))),
    m("HC967", "SCCP prefix metadata: discard captured enclosing decode-limit provenance",
      ["sumeragi::runtime_availability::history::artifact_tests::stored_prefix_metadata_preserves_retired_decode_origin_and_retries_original_source"],
      causes=(ExpectedFailure("HC967 stored prefix metadata retains its original local refusal after scope retirement",
          "crates/iroha_core/src/sumeragi/runtime_availability/history.rs"),)),
    m("HC968", "S8 funded metadata: substitute archive root for canonical field root",
      ["sumeragi::certified_chain::artifacts::metadata::tests::metadata_canonical_root_matches_depth_field_element_and_allocation_boundaries",
       "sumeragi::certified_chain::artifacts::metadata::tests::malformed_metadata_shape_cannot_preempt_original_canonical_root_refusal"],
      causes=(ExpectedFailure("HC968 metadata retains the ordinary canonical root and sole accounting traversal",
          "crates/iroha_core/src/sumeragi/certified_chain/artifacts/metadata/tests.rs"),
          ExpectedFailure("HC968 metadata retains the ordinary canonical root and sole accounting traversal",
          "crates/iroha_core/src/sumeragi/certified_chain/artifacts/metadata/tests.rs"))),
    m("HC969", "SCCP UID release preflight: omit UID holdings and calendar checks before settlement",
      ["smartcontracts::isi::sccp::settle::tests::uid::uid_recipient_holding_refusal_is_pending_and_retries_without_movement"],
      causes=(ExpectedFailure("SCCP UID refusal must preserve the proven burn",
          "crates/iroha_core/src/smartcontracts/isi/sccp/settle/tests/uid.rs"),)),
    m("HC970", "SCCP UID release preflight: check each credit independently instead of its complete ordered prefix",
      ["smartcontracts::isi::sccp::settle::tests::uid::uid_shared_recipient_fee_cap_holds_before_either_credit_and_retries"],
      causes=(ExpectedFailure("SCCP UID refusal must preserve the proven burn",
          "crates/iroha_core/src/smartcontracts/isi/sccp/settle/tests/uid.rs"),)),
    m("HC971", "SCCP source-control release preflight: check each debit alone instead of cumulative source usage",
      ["smartcontracts::isi::sccp::settle::tests::source_controls::source_control_prefix_refusal_keeps_proof_and_both_credits_then_retries"],
      causes=(ExpectedFailure("SCCP source-control refusal must preserve the proven burn",
          "crates/iroha_core/src/smartcontracts/isi/sccp/settle/tests/source_controls.rs"),)),
    m("HC491", "private payment genesis: admit an original monetary carrier before initial policy activation",
      ["private_settlement::carrier::tests::genesis_cannot_consume_any_original_native_monetary_carrier_binding"],
      causes=(ExpectedFailure("genesis cannot admit an original native monetary obligation",
          "crates/iroha_core/src/private_settlement/carrier.rs"),)),
    m("HC492", "private payment policy: treat an ordinary update as initial genesis policy and omit its drain",
      ["smartcontracts::isi::privacy::tests::native_private_policy_schedules_drain_original_obligations_before_activation"]),
    m("HC497", "privacy consensus policy: record an ordinary update at the genesis schedule height",
      ["smartcontracts::isi::privacy::tests::consensus_policy_schedule_rejects_bad_authority_timing_limits_and_overwrite"]),
    m("HC493", "native restart authority: restart every descending parent read at the captured tip",
      ["sumeragi::runtime_availability::tests::descending_global_authority_rechecks_original_sources_with_linear_frame_work"],
      causes=(ExpectedFailure("descending global authority must not restart at the tip for each original parent",
          "crates/iroha_core/src/sumeragi/runtime_availability/tests.rs"),)),
    m("HC494", "native restart metadata: reread the tip and walk the retained header window upwards",
      ["sumeragi::driver::startup_history_tests::startup_history_reads_descending_once_and_returns_original_ascending_window"],
      causes=(ExpectedFailure("startup must read each original header once in descending order",
          "crates/iroha_core/src/sumeragi/driver/startup/history_tests.rs"),)),
    m("HC972", "SCCP settlement: turn a local release or refund precheck refusal into a pending-credit write",
      ["smartcontracts::isi::sccp::settle::tests::inbound_local_capacity_refusal_never_records_a_pending_credit_reason",
       "smartcontracts::isi::sccp::settle::tests::refund_local_capacity_refusal_preserves_pending_reason_and_registration"],
      causes=(ExpectedFailure("HC972 local inbound refusal must not write a pending-credit reason",
          "crates/iroha_core/src/smartcontracts/isi/sccp/settle/tests.rs"),
          ExpectedFailure("HC972 local refund refusal must not write a pending-credit reason",
          "crates/iroha_core/src/smartcontracts/isi/sccp/settle/tests.rs"))),
    m("HC973", "SCCP preflight quantity backing: retain charges from a foreign equal-limit allocation pool",
      ["smartcontracts::isi::sccp::escrow::preflight::tests::bounded_inputs_keep_exact_original_charges_until_drop_and_unwind"],
      causes=(ExpectedFailure("HC973 preflight quantity backing must retain the original allocation pool",
          "crates/iroha_core/src/smartcontracts/isi/sccp/escrow/preflight.rs"),)),
    m("HC974", "SCCP shared policy decoder controls: substitute a foreign equal-limit pool",
      ["state::asset_uid::sccp_decode_tests::sccp_policy_controls_wait_only_for_original_pool_and_retry_after_release"],
      causes=(ExpectedFailure("HC974 policy decoder controls must refuse on the original exhausted pool",
          "crates/iroha_core/src/state/asset_uid.rs"),)),
    m("HC975", "SCCP UID binding graph: substitute a foreign equal-limit pool",
      ["state::asset_uid::binding_custody::tests::sccp_binding_graph_capacity_preserves_original_refusal_before_uid_escape"],
      causes=(ExpectedFailure("HC975 transaction binding must refuse its decoder controls on the original pool before returning the UID",
          "crates/iroha_core/src/state/asset_uid/binding_custody/tests.rs"),)),
    m("HC976", "SCCP native binding retry: retire the original preparation bank on local refusal",
      ["sumeragi::executor::uid_binding_retry_tests::native_worker_binding_control_refusal_keeps_original_bank_after_rollback"],
      causes=(ExpectedFailure("a refused native binding must retain its original execution bank across World rollback",
          "crates/iroha_core/src/sumeragi/executor_uid_binding_retry_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),
    m("HC977", "SCCP native binding completion: notify original-pool callbacks under its bank mutex",
      ["state::asset_uid::binding_custody::retry::tests::native_binding_finish_notifies_original_pool_only_after_bank_unlock"],
      causes=(ExpectedFailure("binding completion callbacks must run after the original bank mutex unlocks",
          "crates/iroha_core/src/state/asset_uid/binding_custody/retry_tests.rs"),)),
    m("HC978", "committee restore: accept invented service by a cancelled or pending target",
      ["state::validator_committee::tests::restore::committee_restore_rejects_invented_target_service_even_after_retirement"],
      causes=(ExpectedFailure("a pending or cancelled target cannot have served under a retired beacon",
          "crates/iroha_core/src/state/validator_committee/tests/restore.rs"),)),
    m("HC1109", "committee restore: excuse a missing registration chosen after the archive",
      ["state::validator_committee::tests::predecessor::a_committee_chosen_after_the_cut_keeps_the_complete_check"],
      causes=(ExpectedFailure("a committee chosen after the archive needs every registration",
          "crates/iroha_core/src/state/validator_committee/tests/predecessor.rs"),)),
    m("HC979", "beacon readiness: sign a different attempt or authority generation with the original share",
      ["beacon::seat_readiness::tests::prepared_beacon_seat_readiness_requires_actual_share_and_exact_context"],
      causes=(ExpectedFailure("the signed DKG must reject a relabeled challenge before custody lookup",
          "crates/iroha_core/src/beacon/seat_readiness.rs"),)),
    m("HC984", "archive prefix resume: trust a retained point without rechecking its frame",
      ['query::archive_finality::tests::archive_prefix_refuses_a_changed_retained_frame_before_trusting_it']),
    m("HC980", "World control admission: allocate the refund scope before the complete field demand",
      ["state::world_acquisition::admission_tests::world_control_capacity_refusal_stays_pending_until_original_external_release"],
      causes=(ExpectedFailure("World control admission must not satisfy its own original release wait",
          "crates/iroha_core/src/state/world_acquisition/admission_tests.rs"),)),
    m("HC982", "SCCP release input admission: allocate the first amount before complete demand",
      ["smartcontracts::isi::sccp::escrow::preflight::tests::complete_release_inputs_refuse_without_refunding_an_admitted_prefix"],
      causes=(ExpectedFailure("SCCP input preparation must not satisfy its own original release wait",
          "crates/iroha_core/src/smartcontracts/isi/sccp/escrow/preflight.rs"),)),
    m("HC983", "SCCP native execution retry: return a refused attempt's own credits to the pool before its refusal reaches the scheduler",
      ["sumeragi::executor::uid_binding_retry_tests::native_worker_binding_rollback_cannot_repeatedly_dispatch_without_external_release"],
      causes=(ExpectedFailure("whole execution rollback repeatedly wakes the same native job without external credit return",
          "crates/iroha_core/src/sumeragi/executor_uid_binding_retry_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),
    m("HC400", "SCCP registration: ignore either required launch gate after native validation",
      ["smartcontracts::isi::sccp::governance::installation_tests::registration_requires_both_launch_gates_even_after_native_preconditions"],
      causes=(ExpectedFailure("SCCP registration must require both launch gates after native preconditions pass",
          "crates/iroha_core/src/smartcontracts/isi/sccp/governance/installation_tests.rs"),)),
    m("HC401", "SCCP enactment: discard the authenticated casting-open s0 before selective lift",
      ["smartcontracts::isi::sccp::governance::anchor_tests::enactment_preserves_casting_open_anchor_for_each_pause_part"],
      causes=(ExpectedFailure("SCCP enactment must preserve the authenticated casting-open anchor for the requested pause part",
          "crates/iroha_core/src/smartcontracts/isi/sccp/governance/anchor_tests.rs"),)),
    m("HC381", "retain a discarded original proposal recovery through its decode refund",
      ["sumeragi::driver::tests::proposal_recovery::proposal_recovery_discard_retires_original_waiter_before_decode_refund"],
      causes=(ExpectedFailure("discarded proposal recovery must not reacquire its original body after decode refund",
          "crates/iroha_core/src/sumeragi/driver/tests/proposal_recovery.rs"),)),
    m("HC876", "fresh global proposal signing ignores withdrawal during asynchronous authoring",
      ["sumeragi::proposal_admission::tests::fresh_payment_receipt_cannot_sign_an_earlier_identical_payload"],
      causes=(ExpectedFailure("a withdrawn receipt must not sign its own payload after same-hash readmission",
          "crates/iroha_core/src/sumeragi/proposal_admission.rs",
          worker_thread="funded-proposal-admission",
          join_source="crates/iroha_core/src/sumeragi/proposal_admission.rs",
          join_message="proposal admission fixture: Any { .. }"),)),
    m("HC869", "fresh proposal signing accepts equal bytes from a retired Queue admission",
      ["sumeragi::proposal_admission::tests::fresh_payment_receipt_cannot_sign_an_earlier_identical_payload"],
      causes=(ExpectedFailure("fresh signing must reject the previous allocation after same-hash readmission",
          "crates/iroha_core/src/sumeragi/proposal_admission.rs",
          worker_thread="funded-proposal-admission",
          join_source="crates/iroha_core/src/sumeragi/proposal_admission.rs",
          join_message="proposal admission fixture: Any { .. }"),)),
    m("HC841", "lend a completed Global proposal without its final Queue admission check",
      ["sumeragi::executor::payload_owner::tests::cached_proposal_admission_rechecks_original_queue_input_before_publication",
       "sumeragi::executor::payload_owner::tests::mixed_proposal_admission_rechecks_original_queue_input_after_encoding"],
      causes=(ExpectedFailure("cached publication must recheck the original Queue admission",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),
          ExpectedFailure("mixed publication must recheck the original Queue admission",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-original-lane-merge-test",
          join_source="crates/iroha_core/src/sumeragi/lanes/merge_tests.rs",
          join_message="original lane fixture: Any { .. }"))),
    m("HC380", "halt consensus when original completed proposal input custody retires",
      ["sumeragi::executor::payload_owner::tests::completed_original_payload_cannot_adopt_clear_and_readmission_during_original_build"],
      causes=(ExpectedFailure("withdrawn original input custody must retry instead of halting consensus",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),
    m("HC377", "omit original native proposal clock admission after worker or restart waits",
      ["sumeragi::executor::proposal_publication::tests::native_original_proposal_rechecks_clock_after_worker_wait_and_restart",
       "sumeragi::lanes::executor::tests::lane_first_proposal_retains_timestamp_admission_through_authoring_and_recovery"],
      causes=(ExpectedFailure("native first proposal must recheck the clock after original worker custody",
          "crates/iroha_core/src/sumeragi/executor/proposal_publication.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),
          ExpectedFailure("lane first proposal must retain its original timestamp through authoring",
          "crates/iroha_core/src/sumeragi/lanes/executor.rs"))),
    m("HC378", "publish a stale proposal recovery after its original request is replaced",
      ["sumeragi::driver::tests::proposal_recovery::proposal_recovery_replacement_rejects_stale_worker_and_retains_only_latest_body"],
      causes=(ExpectedFailure("stale proposal recovery must not publish an admission for a replaced original body",
          "crates/iroha_core/src/sumeragi/driver/tests/proposal_recovery.rs"),)),
    m("HC379", "discard the original terminal proposal recovery failure after replacement",
      ["sumeragi::driver::tests::proposal_recovery::proposal_recovery_terminal_original_propagates_even_after_request_replacement"],
      causes=(ExpectedFailure("terminal proposal recovery must preserve the original failure after request replacement",
          "crates/iroha_core/src/sumeragi/driver/tests/proposal_recovery.rs"),)),
    m("HC987", "payload scheduler: dispatch an already queued acquisition after verified custody",
      ["sumeragi::driver::serve::delivery_tests::completed_custody_retires_only_already_queued_acquires_for_its_full_source"],
      causes=(ExpectedFailure("verified custody must retire the already queued acquire for its exact source",
          "crates/iroha_core/src/sumeragi/driver/delivery_tests.rs"),)),
    m("HC1119", "Bulk ingress: every payload row takes a whole slot of its peer",
      ["sumeragi::driver::tests::kernel::rows_of_a_full_payload_wait_for_a_busy_loop"],
      causes=(ExpectedFailure("a busy loop must not lose rows",
          "crates/iroha_core/src/sumeragi/driver/tests/kernel.rs"),)),
    m("HC1115", "Bulk ingress: any number of payload rows shares one slot",
      ["sumeragi::driver::ingress::tests::a_row_flood_stays_within_the_slots_of_its_peer"],
      causes=(ExpectedFailure("a row flood must stay within the slots of its peer",
          "crates/iroha_core/src/sumeragi/driver/ingress.rs"),)),
    m("HC1116", "payload driver: the author answers a first request beside its own stream",
      ["sumeragi::driver::payload_worker_tests::the_author_sends_each_row_once_to_a_validator_that_asks_early_or_late"],
      causes=(ExpectedFailure("each row must reach each validator once",
          "crates/iroha_core/src/sumeragi/driver/payload_worker_tests.rs"),)),
    m("HC1117", "payload driver: the author never answers a recipient of its own stream",
      ["sumeragi::driver::payload_worker_tests::a_second_request_repairs_lost_rows_during_and_after_the_stream"],
      causes=(ExpectedFailure("a second request must bring every row again",
          "crates/iroha_core/src/sumeragi/driver/payload_worker_tests.rs"),)),
    m("HC1118", "payload driver: a second stream of the same block renews the first request",
      ["sumeragi::driver::payload_worker_tests::a_repeated_proposal_does_not_renew_the_first_request"],
      causes=(ExpectedFailure("a second stream must not leave another request unanswered",
          "crates/iroha_core/src/sumeragi/driver/payload_worker_tests.rs"),)),
    m("HC988", "payload driver: reacquire while exact accepted custody awaits Core delivery",
      ["sumeragi::driver::tests::kernel::pending_custody_coalesces_acquire_only_for_a_wanted_body_in_the_original_pool"],
      causes=(ExpectedFailure("only pending custody accepted by Core can suppress a fresh acquisition",
          "crates/iroha_core/src/sumeragi/driver/tests/kernel.rs"),)),
    m("HC985", "native executor: defer a deterministic time-floor rejection behind the local clock guard",
      ["sumeragi::executor::clock_tests::deterministic_time_floor_rejects_before_local_clock_refusal"],
      causes=(ExpectedFailure("deterministic time-floor rejection must precede local clock refusal",
          "crates/iroha_core/src/sumeragi/executor/clock_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),
    m("HC382", "omit original native CT1 clock resampling at first Prepare",
      ["sumeragi::executor::prepare_admission_tests::ct1_native_first_prepare_rechecks_original_clock_after_execution",
       "sumeragi::executor::clock_tests::prepare_withheld_while_block_time_ahead"],
      causes=(ExpectedFailure("native first Prepare must recheck the original drift after a wall-clock rewind",
          "crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          worker_thread="ct5-paid-original",
          join_source="crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          join_message="called `Result::unwrap()` on an `Err` value: Any { .. }"),
          ExpectedFailure("ordinary native first Prepare must recheck the clock after cached Valid",
          "crates/iroha_core/src/sumeragi/executor/clock_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"))),
    m("HC383", "omit pinned native lane CT1 clock resampling at first Prepare",
      ["sumeragi::lanes::executor::native_decode_tests::native_lane_first_prepare_rechecks_pinned_clock_after_execution"],
      causes=(ExpectedFailure("native lane first Prepare must recheck the pinned drift after a wall-clock rewind",
          "crates/iroha_core/src/sumeragi/lanes/executor/native_decode_tests.rs"),)),
    m("HC384", "recheck fresh proposal progress against its deterministic input floor",
      ["sumeragi::payload::work_tests::fresh_proposal_progress_recheck_uses_captured_time_with_original_signed_input"],
      causes=(ExpectedFailure("fresh proposal progress must use captured time without replacing signed input",
          "crates/iroha_core/src/sumeragi/payload/work_tests.rs"),)),
    m("HC343", "Private root role removal: omit canonical local role deletion",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::read_roles::native_private_read_role_removal_preserves_debit_and_survives_certified_restart"],
      causes=(ExpectedFailure("bank management must delete its dedicated read role through ordinary native authorization",
          "crates/iroha_core/src/sumeragi/amx/native/tests/paid_borrowed_custody/read_roles.rs"),)),

    m("HC801", "Governance pass: charge an item whose rows do not fit the reserved output partition",
      ["governance::parliament_anonymous::world_pass::tests::an_item_whose_rows_do_not_fit_the_partition_stays_due"],
      causes=(ExpectedFailure("an item whose rows do not fit the governance-start partition stays due",
          "crates/iroha_core/src/governance/parliament_anonymous/world_pass_tests.rs"),)),
    m("HC802", "Governance pass: consume a height-progress ticket before the parent's cadence deadline",
      ["governance::parliament_anonymous::world_pass::tests::the_height_progress_ticket_is_due_from_the_parent_cadence_and_ends_at_its_slot"],
      causes=(ExpectedFailure("a height-progress ticket is not due before the parent's cadence deadline",
          "crates/iroha_core/src/governance/parliament_anonymous/world_pass_tests.rs"),)),
    m("HC803", "Governance dispatch: run Parliament items on a root whose selection does not install the family",
      ["governance::parliament_anonymous::world_pass::tests::the_dispatch_runs_parliament_only_on_a_root_that_installs_the_family"],
      causes=(ExpectedFailure("only a pass that ran Parliament's items lets the block execute ballot inputs",
          "crates/iroha_core/src/governance/parliament_anonymous/world_pass_tests.rs"),)),
    m("HC804", "Governance due predicate: report Parliament work on a root that does not install the family",
      ["governance::parliament_anonymous::world_pass::tests::the_dispatch_runs_parliament_only_on_a_root_that_installs_the_family"],
      causes=(ExpectedFailure("a root that does not install the anonymous family has no Parliament due work",
          "crates/iroha_core/src/governance/parliament_anonymous/world_pass_tests.rs"),)),
    m("HC805", "Governance dispatch: treat a local refusal of the pass as a verdict on the block",
      ["state::governance_start::tests::a_local_refusal_defers_the_block_and_a_verdict_abandons_it"],
      causes=(ExpectedFailure("a local refusal of the governance pass defers the block and is never a verdict",
          "crates/iroha_core/src/state/governance_start.rs"),)),
    m("HC806", "Runtime output support: accept the anonymous family on a policy whose wire cannot hold its partition",
      ["runtime::lifecycle_support::tests::the_anonymous_family_needs_wire_room_for_its_governance_start_partition"],
      causes=(ExpectedFailure("the anonymous family needs wire room for its governance-start partition",
          "crates/iroha_core/src/runtime/lifecycle_support.rs"),)),
    m("HC807", "Execution output seal: omit the block's governance block-start rows",
      ["state::output_capacity::producer::tests::network::seal::the_seal_commits_governance_start_rows_ahead_of_every_execution_row"],
      causes=(ExpectedFailure("the executed block commits its governance block-start rows",
          "crates/iroha_core/src/state/output_seal_tests.rs"),)),
    m("HC808", "Anonymous tables restore: accept a due index the attempts and boards do not give",
      ["governance::parliament_anonymous::world_tests::restore_accepts_exactly_the_tables_the_reducer_produces"],
      causes=(ExpectedFailure("a due index that disagrees with its tables is refused",
          "crates/iroha_core/src/governance/parliament_anonymous/world_tests.rs"),)),
    m("HC809", "SCCP fees: ignore the block's own governance pass when exempting a keepalive at execution",
      ["smartcontracts::isi::sccp::fees::tests::a_keepalive_is_exempt_exactly_when_parliament_or_sccp_makes_it_due"],
      causes=(ExpectedFailure("the block's own pass justifies a keepalive's exemption",
          "crates/iroha_core/src/smartcontracts/isi/sccp/fees.rs"),)),
    m("HC810", "Parliament next due time: omit the height-progress ticket",
      ["governance::parliament_anonymous::world_pass::tests::the_next_due_time_is_the_earliest_time_parliament_work_falls_due"],
      causes=(ExpectedFailure("the height-progress ticket is the next due time",
          "crates/iroha_core/src/governance/parliament_anonymous/world_pass_tests.rs"),)),
    m("HC1018", "Global proposer: spend the ballot scan on the saturated ordinary prefix",
      ["queue::pending_order::tests::global_partitions_advance_independently_through_a_saturated_prefix"],
      causes=(ExpectedFailure("a saturated ordinary prefix cannot hide the ballot partition",
          "crates/iroha_core/src/queue/pending_order.rs"),)),
    m("HC1019", "Global proposer: restart a finished partition while the other still has pages",
      ["queue::pending_order::tests::mixed_retries_stop_after_both_partitions_finish_a_sweep"],
      causes=(ExpectedFailure("offset partition cursors must not rearm each other forever",
          "crates/iroha_core/src/queue/pending_order.rs"),)),
    m("HC1039", "Native lane scheduling: leave no share for ready Global work",
      ["sumeragi::lanes::merge::tests::lane_sweep::saturated_lane_prefix_keeps_ready_global_inputs_in_the_same_block"],
      causes=(ExpectedFailure("fresh lanes must leave a fair share for ready Global inputs",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/lane_sweep.rs"),)),
    m("HC1065", "Let a fresh lane proposal outrun the committed merge frontier",
      ["sumeragi::lanes::merge::tests::lane_sweep::recovered_lane_waits_for_its_own_merge_before_certifying_more_work"],
      causes=(ExpectedFailure("a fresh lane frame must wait for its original merge frontier",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/lane_sweep.rs"),)),
    m("HC1066", "Leave an idle live lane asleep when its proposal window reopens",
      ["sumeragi::driver::tests::threaded::retirement_tests::shorter_merge_rotation_wakes_the_original_waiting_lane"],
      causes=(ExpectedFailure("reopened merge capacity must wake the original waiting lane",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),
    m("HC1067", "Lend a newer Queue publication to a stale lane merge window",
      ["sumeragi::lanes::executor::queue_lease_tests::global_advance_between_frontier_and_queue_retries_the_original_admission"],
      causes=(ExpectedFailure("a newer Queue publication must not lend an older merge window",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),)),
    m("HC1068", "Check the availability author's instance only after signing",
      ["sumeragi::driver::payload_worker_tests::foreign_author_instance_is_rejected_before_any_signature"],
      causes=(ExpectedFailure("a foreign author request reached the original signer",
          "crates/iroha_core/src/sumeragi/driver/payload_worker_tests.rs"),)),
    m("HC1127", "Audit an unsigned proposal reservation as signed",
      ["sumeragi::driver::audit::tests::durable_proposal_distinguishes_reservation_from_signature"],
      causes=(ExpectedFailure("an unsigned durable proposal must remain a reservation in the audit",
          "crates/iroha_core/src/sumeragi/driver/audit.rs"),)),
    m("HC1045", "Reserve while the original Queue mutation fence is busy",
      ["sumeragi::lanes::executor::queue_lease_tests::busy_queue_defers_lane_reservation_and_reuses_the_paid_selection"],
      causes=(ExpectedFailure("a busy queue must defer the unreserved lane proposal",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),)),
    m("HC1040", "Global proposer: reuse demand after an empty offer",
      ["sumeragi::executor::payload_owner::tests::empty_offer_resamples_direct_demand_in_the_same_view"],
      causes=(ExpectedFailure("an empty response must release its sampled demand",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-original-lane-merge-test",
          join_source="crates/iroha_core/src/sumeragi/lanes/merge_tests.rs",
          join_message="original lane fixture: Any { .. }"),)),
    m("HC1021", "Native lane scheduling: reserve for ballots already culled by this scan",
      ["sumeragi::lanes::merge::tests::executed_wire_budget::reservation_defers_a_lane_singleton_without_early_global_rescue"],
      causes=(ExpectedFailure("the culling scan must release its own expired ballot reservation",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/executed_wire_budget.rs"),)),
    m("HC1022", "SCCP: require a new endorsement for a restored pause quorum",
      ["smartcontracts::isi::sccp::fast_pause::tests::sccp_pause_panel_latches_restored_quorums_without_another_signature"],
      causes=(ExpectedFailure("restored quorum must latch without a duplicate signature",
          "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause/tests.rs"),)),
    m("HC812", "Anonymous ballot budget: charge no verification reservation for a ballot input",
      ["governance::parliament_anonymous::ballot_input::tests::a_charge_that_does_not_fit_takes_nothing"],
      causes=(ExpectedFailure("a block carries at most B_work ballots, whatever their bytes",
          "crates/iroha_core/src/governance/parliament_anonymous/ballot_input_tests.rs"),)),
    m("HC813", "Anonymous ballot queue: let a second ballot claim a pending (scope, nullifier)",
      ["queue::anonymous_ballots::tests::an_identity_has_one_verified_pending_holder_until_its_carrier_leaves"],
      causes=(ExpectedFailure("a pending identity admits no second holder",
          "crates/iroha_core/src/queue/anonymous_ballots.rs"),)),
    m("HC814", "Anonymous ballot route: route a ballot on a global root whose selection does not install the family",
      ["sumeragi::lanes::routing::tests::an_anonymous_ballot_routes_to_lane_zero_only_where_the_global_root_installs_the_family"],
      causes=(ExpectedFailure("installed: false, scope: Some(Global)",
          "crates/iroha_core/src/sumeragi/lanes/routing.rs"),)),
    m("HC815", "Network output owner: execute a ballot in a block whose governance pass ran no Parliament item",
      ["state::output_capacity::producer::tests::network::ballots::a_ballot_needs_a_block_whose_governance_pass_ran_parliaments_items"],
      causes=(ExpectedFailure("a ballot executed in a block whose pass ran no Parliament item",
          "crates/iroha_core/src/state/output_network_ballot_tests.rs"),)),
    m("HC838", "SR46 drops the native durable refusal before publishing the halt",
      ["sumeragi::driver::tests::kernel::contradiction_refuses_restart_until_quarantine"],
      causes=(ExpectedFailure("the same signing key must be refused on restart",
          "crates/iroha_core/src/sumeragi/driver/tests/kernel.rs"),)),
    m("HC839", "G installation seeds a missing record for a previously active lane",
      ["sumeragi::lanes::registry::startup_isolation_tests::missing_installation_for_an_active_lane_is_record_loss"],
      causes=(ExpectedFailure("global installation cannot seed a previously active lane",
          "crates/iroha_core/src/sumeragi/lanes/registry/startup_isolation_tests.rs"),)),
    m("HC824", "Body store keeps a failed original pending after its height is retired",
      ["sumeragi::bodies::tests::abandoned_pruned_original_does_not_block_a_later_height",
       "sumeragi::driver::persist::tests::pruned_failed_body_does_not_wedge_the_persistence_queue"],
      causes=(ExpectedFailure("a retired failed original must not block a later height",
          "crates/iroha_core/src/sumeragi/bodies/tests.rs"),
          ExpectedFailure("the next height's body is refused behind the abandoned original",
          "crates/iroha_core/src/sumeragi/driver/persist.rs"))),
    m("HC821", "Driver hands a body to the core without body-store admission (a full store wedges the persistence queue)",
      ["sumeragi::driver::tests::kernel::full_store_refuses_body_before_core"],
      causes=(ExpectedFailure("the core never saw the refused body",
          "crates/iroha_core/src/sumeragi/driver/tests/kernel.rs"),)),
    m("HC822", "Body admission gives certificate-named bodies no reserve beyond the fresh share",
      ["sumeragi::driver::custody::tests::certified_body_admitted_when_fresh_share_full"],
      causes=(ExpectedFailure("a body the lock names is admitted while the fresh share is full",
          "crates/iroha_core/src/sumeragi/driver/custody.rs"),)),
    m("HC1112", "Treat newer and unknown signing views as covered by a durable TC",
      ["sumeragi::driver::custody::tests::pressure_requires_durable_coverage_and_keeps_pins"],
      causes=(ExpectedFailure("timeout release must retain newer and unknown reservations and all pins",
          "crates/iroha_core/src/sumeragi/driver/custody.rs"),)),
    m("HC1111", "Retain every signed body despite sustained pressure and a covering durable TC",
      ["sumeragi::driver::tests::conformance::f40_disjoint_full_stores_progress_without_new_capacity"],
      causes=(ExpectedFailure("fixed-capacity stores must make progress",
          "crates/iroha_core/src/sumeragi/driver/tests/conformance.rs"),)),
    m("HC1004", "Restored bodies ignore the sole verified signer reservation ceiling",
      ["sumeragi::driver::custody::tests::attach_preserves_startup_barriers_and_failed_reservations"],
      causes=(ExpectedFailure("a strictly higher durable lock clears the verified restart ceiling",
          "crates/iroha_core/src/sumeragi/driver/custody.rs"),)),
    m("HC1005", "Attaching the restored inventory resets startup record sequences",
      ["sumeragi::driver::custody::tests::attach_preserves_startup_barriers_and_failed_reservations"],
      causes=(ExpectedFailure("attachment must preserve queued record sequences",
          "crates/iroha_core/src/sumeragi/driver/custody.rs"),)),
    m("HC1006", "The driver ignores the exact durable Prepare acknowledgement",
      ["sumeragi::driver::tests::conformance::f40_signed_prefix_recovers_with_quorum_under_pressure"],
      causes=(ExpectedFailure("F40 must recover a delayed Prepare quorum with 2 full members: sumeragi simulation failure",
          "crates/iroha_core/src/sumeragi/driver/tests/conformance.rs"),)),
    m("HC1007", "A body refusal never requests a retained Prepare replay",
      ["sumeragi::driver::tests::conformance::f40_signed_prefix_recovers_with_quorum_under_pressure"],
      causes=(ExpectedFailure("F40 must recover a delayed Prepare quorum with 2 full members: sumeragi simulation failure",
          "crates/iroha_core/src/sumeragi/driver/tests/conformance.rs"),)),
    m("HC1008", "Installation drops keys omitted from configuration despite the same instance log",
      ["sumeragi::driver::persist::tests::omitted_installations_restore_only_same_instance_retired_keys"],
      causes=(ExpectedFailure("an omitted installation must survive as a retired key",
          "crates/iroha_core/src/sumeragi/driver/persist.rs"),)),
    m("HC1009", "Startup omits its original durable body inventory from Prepare recovery",
      ["sumeragi::driver::tests::kernel::startup_retains_only_the_verified_prepare_with_its_stored_body"],
      causes=(ExpectedFailure("restart must replay exactly the durable Prepare with its body",
          "crates/iroha_core/src/sumeragi/driver/tests/kernel.rs"),)),
    m("HC1010", "A visible but unconfirmed safety replacement can seed a restart",
      ["sumeragi::records::tests::restart_retries_directory_sync_before_returning_visible_record"],
      causes=(ExpectedFailure("restart must confirm the visible safety record directory",
          "crates/iroha_core/src/sumeragi/records.rs"),)),
    m("HC1081", "A safety record is written without first flushing the bodies on another device",
      ["sumeragi::bodies::tests::crash_tests::every_crash_state_keeps_the_acknowledged_record_and_the_body_it_names"],
      causes=(ExpectedFailure("a safety record must never survive a crash without the body it names",
          "crates/iroha_core/src/sumeragi/bodies/crash_tests.rs"),)),
    m("HC1080", "A safety record overwrites the replaced file while its replacement is not durable",
      ["sumeragi::bodies::tests::crash_tests::every_crash_state_keeps_the_acknowledged_record_and_the_body_it_names",
       "sumeragi::records::tests::a_plain_replacement_never_writes_into_an_exchanged_record"],
      causes=(ExpectedFailure("an acknowledged safety record must survive a crash whole",
          "crates/iroha_core/src/sumeragi/bodies/crash_tests.rs"),
          ExpectedFailure("a plain replacement must leave the bytes that a crash can bring back",
          "crates/iroha_core/src/sumeragi/records.rs"))),
    m("HC1003", "Body admission lets tiny uncertified proposals consume every entry slot",
      ["sumeragi::driver::custody::tests::fresh_entries_leave_certified_slots_across_restart"],
      causes=(ExpectedFailure("tiny fresh proposals must leave six certified entries",
          "crates/iroha_core/src/sumeragi/driver/custody.rs"),)),
    m("HC823", "Body admission refuses the next applied body once the capacity is full",
      ["sumeragi::driver::custody::tests::next_applied_body_admitted_beyond_the_capacity"],
      causes=(ExpectedFailure("the next applied body may use the record kept beyond the capacity",
          "crates/iroha_core/src/sumeragi/driver/custody.rs"),)),
    m("HC825", "Lock-superseded release judges a body by its first signed view instead of the maximum",
      ["sumeragi::driver::custody::tests::release_keeps_bodies_signed_above_the_lock"],
      causes=(ExpectedFailure("a body signed at or above the lock's view is kept",
          "crates/iroha_core/src/sumeragi/driver/custody.rs"),)),
    m("HC826", "Lock-superseded release is queued with its record instead of after it is durable",
      ["sumeragi::driver::tests::kernel::release_follows_its_lock_record"],
      causes=(ExpectedFailure("a release follows the durable record carrying its lock",
          "crates/iroha_core/src/sumeragi/driver/tests/kernel.rs"),)),
    m("HC828", "Skip notification to readers of a released body file",
      ["sumeragi::bodies::tests::release_cancels_only_readers_of_the_original_file_after_republication",
       "sumeragi::driver::payload_worker_tests::lock_superseded_release_preserves_pending_serve_and_fetch"],
      causes=(ExpectedFailure("the released physical read must report absence",
          "crates/iroha_core/src/sumeragi/bodies/tests.rs"),
          ExpectedFailure("a lock-superseded body must not stop the availability worker",
          "crates/iroha_core/src/sumeragi/driver/payload_worker_tests.rs"))),
    m("HC829", "Delay released reader notification until the native directory sync succeeds",
      ["sumeragi::bodies::tests::removal_sync_refusal_releases_only_the_unlinked_originals_before_retry"],
      causes=(ExpectedFailure("a failed directory sync must not strand the original released reader",
          "crates/iroha_core/src/sumeragi/bodies/tests.rs"),)),

    m("HC334", "omit native final freshness after original encoding and admission waits",
      ["sumeragi::executor::prepare_admission_tests::ct5_post_encoding_clock_advance_rolls_back_actual_begin_and_fees_with_original_decode",
       "sumeragi::executor::clock_tests::sccp_ct5_completion_resamples_clock_and_retains_original_for_certified_retry"],
      causes=(ExpectedFailure("time-sensitive effects must be locally deferred after the last encoding wait",
          "crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          worker_thread="ct5-paid-original",
          join_source="crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          join_message="called `Result::unwrap()` on an `Err` value: Any { .. }"),
          ExpectedFailure("CT5 must resample after completing the original execution before returning Valid",
          "crates/iroha_core/src/sumeragi/executor/clock_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"))),

    m("HC981", "discard the ordinary continuation graph on rollback",
      ["sumeragi::schedule::continuation::tests::ordinary_continuation_requested_and_done_rollback_reuse_exact_graph_at_full_capacity"],
      causes=(ExpectedFailure("ordinary schedule rollback must retain its original graph credit",
          "crates/iroha_core/src/sumeragi/schedule/continuation/tests.rs"),)),

    m("HC335", "reuse cached native Valid without checking the actual wall clock",
      ["sumeragi::executor::prepare_admission_tests::ct5_cached_native_valid_rechecks_freshness_and_exact_signing_source"], causes=(ExpectedFailure("cached native Valid cannot bypass a fresh local clock check",
          "crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          worker_thread="ct5-paid-original",
          join_source="crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          join_message="called `Result::unwrap()` on an `Err` value: Any { .. }"),)),
    m("HC336", "allow a first-Prepare request to substitute the original native result",
      ["sumeragi::executor::prepare_admission_tests::ct5_cached_native_valid_rechecks_freshness_and_exact_signing_source"], causes=(ExpectedFailure("a certificate flag cannot substitute another result",
          "crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          worker_thread="ct5-paid-original",
          join_source="crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          join_message="called `Result::unwrap()` on an `Err` value: Any { .. }"),)),
    m("HC337", "omit native first-signing freshness after execution",
      ["sumeragi::executor::prepare_admission_tests::ct5_cached_native_valid_rechecks_freshness_and_exact_signing_source",
       "sumeragi::executor::clock_tests::sccp_ct5_prepare_signing_resamples_original_after_valid_and_binds_every_coordinate"],
      causes=(ExpectedFailure("native first signing must recheck the actual wall clock after execution",
          "crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          worker_thread="ct5-paid-original",
          join_source="crates/iroha_core/src/sumeragi/executor/prepare_admission_tests.rs",
          join_message="called `Result::unwrap()` on an `Err` value: Any { .. }"),
          ExpectedFailure("CT5 must resample the original clock at Prepare signing after Valid was delivered",
          "crates/iroha_core/src/sumeragi/executor/clock_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"))),
    m("HC257", "Full State executor: omit the uncertified CT1 clock-ahead guard",
      ["sumeragi::executor::clock_tests::prepare_withheld_while_block_time_ahead"],
      causes=(ExpectedFailure("uncertified future block must defer before execution",
          "crates/iroha_core/src/sumeragi/executor/clock_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),
    m("HC258", "Driver Execute: drop the authenticated certified flag before application execution",
      ["sumeragi::driver::tests::sched::certified_execution_flag_reaches_the_application_without_inference"],
      causes=(ExpectedFailure("certified Execute flag reaches the application unchanged",
          "crates/iroha_core/src/sumeragi/driver/tests/sched.rs"),)),
    m("HC1", "evidence: use native lane height instead of original retirement for replay pruning",
      ["sumeragi::evidence::tests::lane_terminal_replay_fence_uses_immutable_retirement_deadline_and_original_incarnation"]),
    m("HC2", "staking: omit original lane custody and exact registration revalidation",
      ["sumeragi::penalties::tests::original_lane_liability_checks_exact_registration_before_exposure",
       "sumeragi::penalties::tests::lane_liability_rejects_changed_incarnation_policy_and_same_tenure_escrow"]),
    m("HC3", "penalties: use native lane subject height as the global admission-delay clock",
      ["sumeragi::penalties::tests::original_lane_liability_slashes_retired_owner_without_using_native_height",
       "sumeragi::evidence_history::lane::tests::native_lane_original_genesis_escrow_is_debited_only_by_delayed_authenticated_admission"]),
    m("HC4", "admission: omit the original lane retirement deadline preflight",
      ["sumeragi::evidence_history::lane::tests::lane_admission_capture_checks_inclusive_deadline_and_missing_original_incarnation"]),
    m("HC5", "admission: retain terminal source failures as locally retryable jobs",
      ["sumeragi::evidence_history::lane::tests::terminal_lane_source_failure_cannot_pin_competing_original_admission_forever",
       "sumeragi::evidence_history::lane::tests::local_proposer_skips_terminal_lane_source_without_deleting_observation"]),
    m("HC6", "history: discard original completed owner on decoder-limit handoff refusal",
      ["sumeragi::evidence_history::lane_read::tests::completed_lane_history_retains_original_owner_on_finish_decode_refusal"]),
    m("HC7", "evidence: classify typed local decoder refusal as invalid original proof",
      ["sumeragi::evidence::codec_tests::native_decode_refusal_refunds_capture_without_blaming_original_proof",
       "sumeragi::evidence::codec_tests::persisted_root_decode_refusal_retains_original_validation_cut_for_retry"]),
    m("HC8", "executor: classify local payload decode refusal as cached invalid data",
      ["sumeragi::executor::publication_tests::payload_decode_refusal_retains_available_owner_without_negative_cache"]),
    m("HC10", "history: skip original caller scratch admission before proposal/RS16 reconstruction",
      ["sumeragi::certified_chain::tests::state_certificate::state_certificate_signed_availability_scratch_uses_original_query_allowance",
       "sumeragi::certified_chain::terminal_selection::tests::terminal_amx_prefix_refuses_original_payload_scratch_without_advancing",
       "sumeragi::certified_chain::terminal_selection::tests::terminal_amx_prefix_refuses_original_rs16_scratch_without_advancing"]),
    m("HC11", "history: use a warm decoded body instead of rereading the pinned durable certificate",
      ["sumeragi::certified_chain::tests::durable_certificate_read_rejects_checksum_valid_corruption_after_cache_warm"]),
    m("HC12", "beacon: allocate children before complete original prepaid session admission",
      ["beacon::validation::tests::beacon_verification_reserves_exact_buffers_and_refuses_before_unfunded_work"]),
    m("HC13", "certificate query: construct aggregate pairing scratch without original request admission",
      ["sumeragi::certified_chain::tests::state_certificate::state_certificate_pairing_constructor_refusal_preserves_original_source_for_retry"]),
    m("HC15", "committed body reader: duplicate the original decoded quorum certificate at handoff",
      ["sumeragi::block_store::committed_read::tests::committed_read_returns_original_qc_backing_after_projection_refusal_and_retry"]),
    m("HC16", "lane custody: clone decoded signers without original-pool admission",
      ["sumeragi::lanes::custody::tests::original_signer_state_handoff_retains_backing_and_refuses_foreign_pool",
       "sumeragi::lanes::custody::tests::original_signer_world_handoff_admits_both_generations_before_replacing_either",
       "state::deserialize::native_lane_custody_tests::native_lane_signer_snapshot_retains_exact_raw_source_until_both_cuts_are_funded"]),
    m("HC17", "native control: accept an execution tip from another published hash journal",
      ["sumeragi::epoch_beacon::producer::tests::control_requires_original_tip_and_matching_published_hash_journal"]),
    m("HC18", "lane samples: retain or append samples without original-pool admission",
      ["sumeragi::lanes::custody::tests::sample_state_admission_refuses_unfunded_source",
       "sumeragi::lanes::step::sample_owner_tests::sample_finalizer_refusal_preserves_exact_source_and_retry_funds_only_suffix",
       "state::deserialize::native_lane_custody_tests::native_lane_sample_snapshot_retains_raw_source_through_both_cut_refusal_and_retry"]),
    m("HC19", "AMX: classify local decoder refusal as a deterministic instruction failure",
      ["sumeragi::amx::tests::amx_anchor_decode_refusal_cannot_publish_even_when_instruction_error_is_caught",
       "sumeragi::amx::tests::amx_relay_decode_refusal_keeps_original_undecided_record_and_retries_proof"]),
    m("HC20", "stored result reader: classify local decoder refusal as corrupt storage",
      ["sumeragi::block_store::body_read::tests::stored_result_decode_refusal_retains_original_decoded_owners_and_retries",
       "sumeragi::block_store::committed_read::tests::committed_result_decode_refusal_keeps_original_read_slot_and_retries"]),
    m("HC21", "root startup: substitute a foreign Kura for the original State store",
      ["sumeragi::node::tests::root_owner_tests::prepared_root_uses_original_state_store"]),
    m("HC22", "queue: omit the original signed entrypoint security-domain check",
      ["queue::tests::queue_rejects_preaccepted_foreign_external_before_custody",
       "queue::tests::queue_rejects_preaccepted_foreign_commitment_before_custody",
       "queue::tests::queue_rejects_preaccepted_foreign_reveal_before_custody"]),
    m("HC24", "stored result reader: allocate a replacement diagnostic after local refusal",
      ["sumeragi::block_store::body_read::tests::stored_result_decode_refusal_retains_original_decoded_owners_and_retries",
       "sumeragi::block_store::committed_read::tests::committed_result_decode_refusal_keeps_original_read_slot_and_retries"]),
    m("HC23", "P2P startup: ignore refusal by the original retained subscription actor",
      ["sumeragi::node::tests::p2p_owner_tests::network_start_rejects_closed_retained_actor_before_driver_files"]),
    m("HC25", "stored certificate decoder: classify physical allocator refusal as corruption",
      ["sumeragi::block_store::body_read::tests::stored_certificate_allocator_refusal_keeps_original_read_and_retries",
       "sumeragi::block_store::committed_read::tests::committed_certificate_allocator_refusal_retains_original_slot_and_retries"]),
    m("HC26", "AMX: grant global coordinator authority to private-root bootstrap",
      ["sumeragi::node::tests::dataspace_roots::amx_scope_tests::signed_private_genesis_cannot_install_global_amx_coordinator",
       "executor::root_scope::tests::amx_roles::every_amx_coordinator_instruction_rejects_private_execution_before_proof_decoding"]),
    m("HC27", "execution root: discard local metadata decode refusal before publication",
      ["sumeragi::node::tests::dataspace_roots::scope_refusal_tests::signed_private_work_keeps_scope_decode_refusal_local_and_retries_original_carrier"]),
    m("HC28", "read-only scope: turn local decoder refusal into a completed query/VM error",
      ["sumeragi::node::tests::dataspace_roots::scope_refusal_tests::signed_private_manifest_query_does_not_turn_scope_refusal_into_permanent_error",
       "sumeragi::node::tests::dataspace_roots::scope_refusal_tests::signed_private_host_query_keeps_scope_refusal_out_of_completed_vm_errors"]),
    m("HC29", "lane batch: classify local decoder refusal as malformed or Invalid",
      ["sumeragi::lanes::tests::original_signed_batch_decode_preserves_exact_local_refusal_and_terminal_limits",
       "sumeragi::lanes::registry::tests::authenticated_registry_batch_decode_refusal_is_retryable_not_byzantine",
       "sumeragi::lanes::executor::native_decode_tests::signed_four_validator_lane_execution_refusal_never_caches_invalid_or_publishes",
       "sumeragi::lanes::executor::native_decode_tests::signed_four_validator_lane_recovery_keeps_available_phase_and_exact_original_owners"]),
    m("HC31", "lane canonicalization: allocate replacement input and output payloads",
      ["sumeragi::lanes::tests::signed_lane_batch_canonical_validation_preserves_original_bytes_without_new_allocations"]),
    m("HC30", "registry: turn original scope or permission decode refusal into a completed fee or authorization outcome",
      ['sumeragi::node::tests::dataspace_roots::scope_refusal_tests::signed_private_contract_lookup_does_not_turn_scope_refusal_into_vm_permission_denial',
       'sumeragi::node::tests::dataspace_roots::scope_refusal_tests::signed_private_account_permission_read_defers_without_constructing_a_json_token',
       'validation_fee::tests::registry_refusal_tests::signed_fee_runtime_read_does_not_turn_scope_refusal_into_a_nonmatching_origin',
       'validation_fee::tests::registry_refusal_tests::original_retained_fee_registry_does_not_publish_local_decode_refusal_as_malformed',
       'smartcontracts::isi::world::isi::tests::signed_payout_scope_refusal_cannot_publish_a_parliament_terminal_outcome',
       'executor::permission_payload_deferral_tests::payload_constraints_defer_a_local_refusal']),
    m("HC32", "original decode refusals: erase reward-credit, native worker, Kaigi and SCCP policy retryability",
      ["validation_fee_rewards::tests::original_fee_credit_alias_decode_refusal_preserves_balance_and_retries",
       "validation_fee_rewards::tests::original_fee_credit_owner_decode_refusal_preserves_exact_binding_and_retries",
       "sumeragi::executor::publication_tests::context_proof_decoder_refusal_retains_original_inputs_and_retries",
       "sumeragi::executor::publication_tests::native_context_archive_decoder_refusal_retains_original_execution_and_retries",
       'smartcontracts::isi::kaigi::typed_deferral_tests::stored_record_refusal_is_sticky_and_retries_original_json_without_publication',
       'smartcontracts::isi::kaigi::typed_deferral_tests::indexed_record_refusal_preserves_unregister_guard_and_original_retry',
       'state::deserialize::kaigi_typed_deferral_tests::restored_kaigi_record_refusal_is_deferred_and_retries_original_snapshot',
       'smartcontracts::isi::kaigi::relay_typed_deferral_tests::registration_refusal_preserves_original_relay_retirement_and_retry',
       'smartcontracts::isi::kaigi::relay_typed_deferral_tests::feedback_refusal_preserves_both_original_relay_rows_and_retry',
       'smartcontracts::isi::kaigi::relay_typed_deferral_tests::allowlist_refusal_prevents_domain_metadata_publication_and_retries_original_json',
       'smartcontracts::isi::kaigi::relay_typed_deferral_tests::checked_record_writer_refusal_keeps_original_create_unpublished_and_retries',
       'state::deserialize::kaigi_relay_typed_deferral_tests::restored_registration_refusal_retains_original_snapshot_and_retry',
       'state::deserialize::kaigi_relay_typed_deferral_tests::restored_allowlist_refusal_retains_original_snapshot_and_retry',
       'state::world_construction_tests::world_constructor_registration_refusal_is_fallible_and_retries_original_source',
       'state::world_construction_tests::world_constructor_record_refusal_is_fallible_and_retries_original_source',
       'smartcontracts::isi::kaigi::relay_typed_deferral_tests::lineage_refusal_preserves_original_relay_retirement_and_retry',
       'smartcontracts::isi::kaigi::relay_typed_deferral_tests::primary_alias_refusal_preserves_original_registration_and_retry',
       'execution_attempt::tests::json_scoped_refusal_preserves_original_context_source_and_retry',
       'smartcontracts::isi::kaigi::relay_typed_deferral_tests::live_manifest_dependency_refusal_preserves_original_route_and_retry',
       'smartcontracts::isi::asset::isi::sccp_balance_tests::asset_policy_decode_distinguishes_invalid_bytes_from_local_resources',
       'state::asset_uid::sccp_decode_tests::binding_roster_and_usage_keep_decoder_refusals_separate_from_malformed_state',
       'smartcontracts::isi::asset_uid::tests::sccp_uid_preflight_keeps_original_decode_refusal_out_of_pending_credit_results',
       'smartcontracts::isi::sccp::settle::tests::uid::sccp_enrolled_precheck_retains_original_decode_refusal_without_movement',
       'smartcontracts::isi::sccp::settle::tests::uid::sccp_enrollment_categories_forward_original_uid_fi_and_system_decode_refusals',
       'state::retail_daily_limit_state::tests::sccp_retail_reads_preserve_decoder_refusals_and_reject_malformed_rows',
       'smartcontracts::isi::asset::isi::sccp_balance_tests::sccp_fx_custody_guards_preserve_decoder_refusals',
       'smartcontracts::isi::asset::isi::sccp_balance_tests::sccp_scope_and_domain_gates_preserve_original_sns_decode_refusals',
       'smartcontracts::isi::sccp::settle::tests::sorafs::sccp_unrelated_sorafs_reserve_decode_refusal_aborts_release_without_pending_credit_refusal',
       'smartcontracts::isi::sorafs_reserve::tests::sccp_reserve_guard_preserves_terminal_and_predecessor_decode_owners',
       'smartcontracts::isi::sorafs_moderation::tests::sccp_unrelated_moderation_challenge_decode_refusal_defers_full_precheck',
       'smartcontracts::isi::sorafs_moderation::tests::sccp_moderation_nested_challenge_case_and_outcome_readers_keep_original_refusal']),
    m("HC33", "credit refusal classifier: borrow any active scope for a stream declaration or inner format limit",
      ["execution_attempt::tests::norito_stream_archive_cap_is_terminal_inside_an_outer_decode_scope",
       "execution_attempt::tests::norito_inner_format_limits_are_terminal_under_a_wider_outer_scope"]),
    m("HC35", "SNS permission projection: turn original local refusal into a completed permission rejection",
      ["executor::tests::original_sns_alias_domain_permission_refusal_retries_without_a_rejection",
       "executor::tests::original_sns_domain_transfer_permission_refusal_retries_without_a_rejection"]),
    m("HC36", "claim fee exemption: turn original metadata or alias read refusal into a paid fee verdict",
      ["executor::tests::original_claim_metadata_refusal_defers_fee_quote_and_retries_exact_payload",
       "executor::tests::original_claim_alias_refusal_after_metadata_defers_fee_quote_and_retries"]),
    m("HC37", "fee selector: turn canonical account or NPoS currency read refusal into absence",
      ["block::original_canonical_account_refusal_does_not_fall_through_to_alias_absence",
       "executor::tests::original_network_xor_pin_refusal_defers_quote_and_retries_same_parameter"]),
    m("HC34", "native maintenance: omit applied native transcripts from dedicated pool accounting",
      ['fastpq::source_reservation::admission::tests::native_authorization_has_no_entry_until_an_applied_transcript_and_drops_atomically',
       'fastpq::source_reservation::admission::tests::native_pool_overflow_cannot_borrow_ordinary_or_governance_reservations']),


    m("HC38", "routing: publish an original SNS read refusal as a completed route error",
      ["queue::router::tests::original_dataspace_alias_read_refusal_keeps_routing_retryable",
       "queue::router::tests::original_physical_policy_read_refusal_never_enters_captured_row",
       "executor::root_scope::tests::original_private_instruction_routing_refusal_latches_before_scope_verdict"]),
    m("HC39", "native routing: publish original scope or policy JSON refusal as invalid context",
      ["state::network_policy_routes::tests::original_root_scope_read_refusal_does_not_publish_invalid_native_context",
       "state::network_policy_routes::tests::original_lane_policy_read_refusal_after_root_keeps_exact_capture_retryable"]),

    m("HC40", "account routing: turn original SNS or canonical account read refusal into a completed mismatch",
      ['queue::router::tests::account_refusal_tests::original_account_target_refusal_never_selects_the_default_route', 'queue::router::tests::account_refusal_tests::original_canonical_account_matcher_preserves_decode_refusal_and_retry', 'queue::router::tests::account_refusal_tests::original_signed_account_matcher_refusal_is_not_a_mismatch_or_panic', 'queue::router::tests::account_refusal_tests::original_native_policy_account_matcher_retains_refusal_before_route_selection']),

    m("HC41", "parameter control: use a private account rule for global physical policy",
      ["queue::router::alias_registry_routing_tests::parameter_control_preserves_global_physical_route_before_private_account_rule",
       "queue::router::alias_registry_routing_tests::alias_registry_routing_paid_post_genesis_dataspace_domain_and_renewal",
       "queue::router::alias_registry_routing_tests::alias_registry_routing_cold_replay_with_expanded_catalog_preserves_paid_bootstrap"]),

    m("HC42", "SNS auto-renew: reject exact current-owner replacement after authenticated account rekey",
      ['smartcontracts::isi::sns::rekey_auto_renew_tests::signed_rekey_current_owner_can_replace_stale_auto_renew_configuration', 'smartcontracts::isi::sns::rekey_auto_renew_tests::signed_rekey_same_configuration_requires_owner_replacement_cas', 'smartcontracts::isi::sns::rekey_auto_renew_tests::signed_rekey_disabled_clean_record_requires_exact_owner_revision']),
    m("HC43", "certified history: classify an original local read refusal as malformed committed input",
      ['sumeragi::certified_chain::refusal_tests::original_result_frame_refusal_is_local_and_same_bytes_retry', 'sumeragi::certified_chain::refusal_tests::original_successor_history_refusal_is_local_and_same_source_retries', 'sumeragi::certified_chain::tests::state_certificate::state_certificate_native_qc_decode_refusal_is_capacity_and_retries_original_source']),
    m("HC45", "payload worker: discard the original typed local decoder refusal",
      ["sumeragi::executor::payload_refusal_tests::original_available_payload_local_decode_refusal_transfers_typed_original_reason_and_retry"]),
    m("HC46", "decode classifier: reject a valid original under a surviving narrower caller depth",
      ["execution_attempt::tests::original_surviving_narrow_decode_depth_refusal_retries_identical_bytes",
       "sumeragi::executor::payload_refusal_tests::original_available_payload_narrow_depth_refusal_transfers_typed_original_reason_and_retry"]),
    m("HC44", "execution worker: discard original validation and certificate read refusal before retry diagnostics",
      ["sumeragi::executor::validation_refusal_tests::original_post_merge_validation_refusal_retains_worker_owner_and_exact_available_retry",
       "sumeragi::executor::validation_refusal_tests::original_prepared_certificate_read_refusal_retains_worker_owner_and_funded_execution"]),
    m("HC49", "staking payload: erase original evidence and State preparation refusal owners",
      ["sumeragi::penalties::tests::original_staking_payload_refusal_retains_evidence_pool_and_exact_assembly_retry",
       "sumeragi::executor::publication_tests::original_staking_payload_worker_retains_pool_refusal_and_exact_queued_retry"]),


    m("HC47", "availability attempts: discard original local read or queued retry ownership",
      ['sumeragi::certified_chain::refusal_tests::original_availability_history_refusal_is_pending_without_corruption', 'sumeragi::certified_chain::refusal_tests::original_availability_constructor_refusal_retries_without_installing_authority', 'sumeragi::driver::exec::refusal_tests::append_refusal_keeps_original_commit_and_release_owner_until_durable', 'sumeragi::driver::serve::tests::refused_metadata_owner_cannot_be_replaced_by_another_peer_during_backoff']),
    m("HC51", "lane history: erase original archive, prefix, evidence or proposal policy refusal",
      ['sumeragi::runtime_availability::history::source_refusal_tests::original_archive_read_refusal_preserves_pool_release_and_same_lane_prefix', 'sumeragi::runtime_availability::history::source_refusal_tests::original_certificate_projection_refusal_preserves_pool_release_and_exact_carrier', 'sumeragi::runtime_availability::history::source_refusal_tests::original_lane_evidence_handoff_preserves_actual_decode_refusal_and_exact_cut', 'sumeragi::lanes::registry::tests::original_native_lane_authority_refusal_reaches_merge_and_original_pool_retry', 'sumeragi::evidence::tests::original_lane_history_refusal_reaches_evidence_without_recovery_or_rejection', 'sumeragi::executor::publication_tests::original_lane_policy_proposal_refusal_retains_worker_owner_and_exact_queued_retry']),
    m("HC87", "stake-index quantities: release original magnitude charges before their physical owners",
      ["smartcontracts::isi::staking::tests::stake_index_quantities_prepaid_and_borrowed_from_original_pool"]),
    m("HC94", "replay completion: accept replacement source configuration after receipt retirement",
      ["sumeragi::executor::publication_tests::replay_completion_retirement_keeps_exact_source_and_original_pool_retry"]),
    m("HC53", "network time: omit host suspension from admission time and probe custody",
      ['time::tests::suspend_inclusive_clock_advances_admission_and_expires_retained_probes', 'time::tests::suspend_inclusive_clock_counts_entire_probe_round_trip']),
    m("HC48", "incumbent authority and key lifecycle: turn local read refusal into completed instruction failure",
      ['state::validator_committee::tests::refusal::original_incumbent_history_refusal_keeps_authority_and_same_source_retry', 'state::validator_committee::tests::refusal::original_credentials_authority_refusal_keeps_command_and_same_source_retry', 'state::validator_committee::tests::refusal::original_credentials_command_decode_refusal_has_no_publication_and_retries', 'state::validator_committee::tests::refusal::original_beacon_public_state_decode_refusal_defers_before_installation', 'state::validator_committee::tests::refusal::original_tle_public_state_decode_refusal_defers_before_installation', 'state::validator_committee::tests::refusal::original_staking_authority_refusal_keeps_exit_overlay_and_same_signed_retry']),
    m("HC50", "original NPoS policy: erase local decoder refusal as absent authority",
      ['state::validator_committee::tests::refusal::original_npos_parameter_refusal_does_not_become_missing_staking_policy', 'state::validator_committee::tests::refusal::original_npos_exit_policy_refusal_keeps_stake_and_same_signed_retry', 'state::validator_committee::tests::refusal::original_npos_reserve_validation_refuses_without_changing_current_or_undo', 'smartcontracts::ivm::host::return_resource_tests::original_npos_policy_refusal_preserves_host_seed_projection_and_retries', 'sumeragi::evidence::tests::original_npos_policy_refusal_cannot_prune_retained_evidence', 'state::validator_committee::tests::refusal::late_original_npos_activation_read_refusal_rolls_back_and_same_signed_retry', 'sumeragi::evidence_history::lane::tests::original_lane_observer_late_policy_refusal_retains_observation_and_retries']),

    m("HC52", "checkpoint reader: turn original binary decoder refusal into completed invalidity",
      ['sumeragi::finality::tests::original_checkpoint_binary_refusal_is_local_and_retries_exact_original_source']),
    m("HC54", "beacon custody: accept a genuine same-roster DKG from another authority generation",
      ['state::validator_committee::tests::generation::committee_bootstrap_rejects_genuine_dkg_from_another_generation', 'state::validator_committee::tests::generation::committee_restore_rejects_genuine_dkg_from_another_generation']),
    m("HC95", "native AMX participant: let a certified Begin authorize a different signed debit source",
      ["sumeragi::amx::native::tests::native_amx_paid_commit_survives_certified_restart_and_rejects_bypass"]),
    m("HC1061", "native AMX participant: admit a full receiver at Prepare",
      ["sumeragi::amx::native::tests::native_amx_full_receiver_votes_no_and_certified_abort_reserves_refund_capacity"],
      causes=(ExpectedFailure("a full receiver must refuse the leg before escrow",
          "crates/iroha_core/src/sumeragi/amx/native/tests.rs"),)),
    m("HC1062", "native AMX participant: let unrelated credits consume pending delivery or refund capacity",
      ["sumeragi::amx::native::tests::native_amx_certified_commit_reserves_receiver_capacity_and_survives_tighter_limit"],
      causes=(ExpectedFailure("pending Yes must reserve delivery and refund capacity",
          "crates/iroha_core/src/sumeragi/amx/native/tests.rs"),)),
    m("HC1063", "native AMX participant: reapply mutable credit controls to certified settlement",
      ["sumeragi::amx::native::tests::native_amx_certified_commit_reserves_receiver_capacity_and_survives_tighter_limit"],
      causes=(ExpectedFailure("a tighter holding limit cannot veto an original certified settlement",
          "crates/iroha_core/src/sumeragi/amx/native/tests.rs"),)),
    m("HC1064", "native AMX participant: retain closed records after their prepared votes expire",
      ["sumeragi::amx::native::tests::native_amx_pruning_retires_only_closed_records_and_preserves_late_delivery"],
      causes=(ExpectedFailure("authenticated pruning must reclaim a closed monetary record with its vote",
          "crates/iroha_core/src/sumeragi/amx/native/tests.rs"),)),
    m("HC55", "fee reward claims: ignore signed custody, entitlement and beneficiary preconditions",
      ['validation_fee_rewards::tests::signed_fee_reward_claim_rejects_every_changed_binding_before_mutation']),
    m("HC56", "shared custody: omit fee obligations from the combined staking and reward reserve floor",
      ['validation_fee_rewards::tests::shared_fee_stake_reward_custody_is_additive']),
    m("HC57", "startup replay: acknowledge a changed certificate or availability source as an exact retry",
      ['sumeragi::executor::replay::tests::completed_replay_rejects_altered_certificate_and_source_without_losing_exact_retry']),
    m("HC58", "shared network currency: admit substitute, scoped or wrong-precision XOR custody",
      ['validation_fee_rewards::tests::canonical_network_xor_is_required_before_fee_reward_state_changes',
       'state::network_xor::tests::network_xor_rejects_wrong_definition_scope_and_precision',
       'smartcontracts::isi::staking::tests::staking_registration_rejects_wrong_xor_shape_with_transaction_rollback',
       'validation_fee_rewards::tests::public_fee_reward_claim_rejects_wrong_network_xor_without_writes_and_retries_original_plan']),
    m("HC59", "beacon reducer: retain a well-formed but unverified partial signature",
      ['beacon::tests::threshold_beacon_inline_reducer_rejects_invalid_share_without_losing_original_slots']),
    m("HC60", "publication preparation: erase the original pool refusal at scheduler handoff",
      ['sumeragi::executor::preparation::tests::certificate_capacity_refusal_reaches_scheduler_with_original_release_and_execution']),
    m("HC61", "lane anchor history: turn original pool refusal into an invalid anchor verdict",
      ['sumeragi::lanes::executor::native_decode_tests::anchor_read_refusal_retains_original_lane_body_until_capacity_returns',
       'sumeragi::lanes::evidence::tests::anchor_history_refusal_retains_exact_source_through_lane_evidence_retry']),
    m("HC62", "prepared block custody: accept a different shared control carrying identical certified bytes",
      ['sumeragi::executor::publication_tests::prepared_block_moves_original_graph_and_rejects_replaced_shared_control']),
    m("HC885", "Executor replaces its funded Queue before validation",
      ["sumeragi::test_chain::native_payment::funded_queue_payment_survives_kura_crash_cuts_refusal_and_replay"],
      causes=(ExpectedFailure("the funded proposal must retain its original Queue before validation",
          "crates/iroha_core/src/sumeragi/test_chain/native_payment.rs",
          worker_thread="funded-queue-replay",
          join_source="crates/iroha_core/src/sumeragi/test_chain/native_payment.rs",
          join_message="called `Result::unwrap()` on an `Err` value: Any { .. }"),)),
    m("HC871", "State publication: transfer a deferred fee journal to a replacement Queue",
      ["sumeragi::executor::archive_tests::partial_archive_failure_retains_exact_decision_and_retries_without_reexecution_or_notifications"],
      causes=(ExpectedFailure("State refusal must retain the original Queue for fee release and cleanup",
          "crates/iroha_core/src/sumeragi/executor/archive_tests.rs",
          worker_thread="sumeragi-archive-test",
          join_source="crates/iroha_core/src/sumeragi/executor/archive_tests.rs",
          join_message="called `Result::unwrap()` on an `Err` value: Any { .. }"),)),
    m("HC870", "State publication: accept durable output substitution under the same signed header and certificate",
      ['sumeragi::executor::publication_tests::publication_refuses_durable_substitution_with_identical_header_and_certificate']),
    m("HC63", "State publication: erase original physical lock or allocation refusal before scheduler retry",
      ['sumeragi::executor::publication::tests::state_publication_lock_refusals_reach_scheduler_with_original_execution_and_release',
       'sumeragi::executor::publication::tests::state_execution_and_membership_refusals_preserve_actual_release_owners']),
    m("HC64", "committed archive capture: erase original history or archive index refusal",
      ['sumeragi::executor::archive_tests::committed_archive_index_refusal_retains_original_release_and_exact_publication',
       'sumeragi::executor::archive_tests::committed_archive_cold_history_refusal_retains_original_pool_and_exact_publication']),
    m("HC65", "cold publication preparation: erase the original execution refusal before scheduler retry",
      ['sumeragi::executor::preparation::tests::cold_prepare_refusal_retains_original_finishing_owner_and_exact_release',
       'sumeragi::executor::preparation::tests::cold_prepare_validation_refusals_retain_original_storage_owners']),
    m("HC66", "opaque host effects derive unsigned staking or selected SoraFS authority",
      ['executor::opaque_monetary_tests::raw_ivm_staking_trigger_requires_signed_monetary_plan',
       'smartcontracts::isi::sorafs_authority::tests::delegated_trigger_cannot_exercise_selected_holder_credit_authority']),
    m("HC67", "live multisig proposal: classify a local decoder refusal as malformed authority",
      ['smartcontracts::isi::multisig::tests::proposal_attempt::live_multisig_proposal_decode_refusal_retries_original_signed_xor_transfer']),
    m("HC68", "retained multisig proposal: accept an unapproved body or rebound physical row",
      ['smartcontracts::isi::multisig::tests::proposal_attempt::live_multisig_proposal_body_binding_rolls_back_original_signed_xor_transfer',
       'smartcontracts::isi::multisig::tests::proposal_attempt::live_multisig_proposal_missing_malformed_and_rebound_state_are_not_deferrals',
       'queue::router::tests::persisted_multisig_body_binding_and_local_refusal_reach_signed_queue_admission',
       'state::deserialize::decode_tests::restored_multisig_proposals_require_exact_body_and_preserve_local_read_refusal']),
    m("HC69", "multisig cancellation and expiry: treat unfinished custom decoding as a nonmatch",
      ['smartcontracts::isi::multisig::tests::proposal_attempt::cancel_wrapper_decode_refusal_rolls_back_and_retries_original_signed_approval',
       'smartcontracts::isi::multisig::tests::proposal_attempt::expiry_child_decode_refusal_rolls_back_and_retries_original_signed_approval']),
    m("HC70", "multisig queue traversal: ignore the native deferred execution depth bound",
      ['queue::router::tests::persisted_multisig_chain_is_checked_in_linear_expansions']),
    m("HC71", "original World Cell acquisition: discard typed physical contention through infallible initialization",
      ['sumeragi::executor::preparation::tests::cold_prepare_validation_refusals_retain_original_storage_owners']),
    m("HC72", "prepared certificate reader: stringify actual State view contention",
      ['sumeragi::executor::validation_refusal_tests::prepared_certificate_busy_retries_same_execution_after_original_reader_release']),
    m("HC73", "physical history contention: substitute logical membership cleanup as the retry source",
      ['state::storage_transactions::history::tests::physical_history_busy_ignores_logical_cleanup_and_retries_actual_release',
       'sumeragi::executor::publication::tests::state_publication_lock_refusals_reach_scheduler_with_original_execution_and_release']),
    m("HC74", "committed-head retry: let a timer replace the original refusing source",
      ["sumeragi::driver::exec::source_retry_tests::committed_head_waits_for_original_release_across_prepare_append_and_commit"]),
    m("HC75", "DA cold reconstruction: refund original allocation while physical writers remain held",
      ["state::da_hydration::release_tests::original_cold_da_refunds_follow_all_rebuild_and_rewind_writers"]),
    m("HC76", "execution producer retry: let timers replace original physical refusal custody",
      ["sumeragi::driver::exec::producer_retry_tests::every_execution_producer_retains_original_source_until_actual_release"]),
    m("HC78", "execution producer cancellation: resurrect an original in-flight request when its context returns",
      ["sumeragi::driver::exec::producer_retry_tests::cancellation_stays_final_when_the_identical_context_and_request_return"]),

    m("HC77", "pending ingress admission: let loop progress replace the original refusing source",
      ["sumeragi::driver::witness_admission_tests::pending_capacity_requires_original_release_despite_foreign_wake_and_huge_clock"]),
    m("HC80", "admitted ingress eviction: refund original capacity beneath pending and ingress mutexes",
      ["sumeragi::driver::witness_admission_tests::admitted_ingress_eviction_refunds_only_after_pending_and_ingress_mutexes_release"]),
    m("HC79", "completed replay acknowledgement: stringify original encoding capacity refusal",
      ["sumeragi::executor::replay::tests::completed_replay_retains_exact_receipt_through_original_pool_scratch_refusal"]),
    m("HC81", "native beacon readiness: stringify the original startup control refusal",
      ["sumeragi::executor::publication_tests::beacon_startup_retains_original_capacity_through_worker_channel_and_node"]),
    m("HC82", "cold World-root verification: stringify the original storage refusal",
      ["sumeragi::test_chain::tests::world_state_tests::world_root_verification_preserves_original_writer_refusal_and_exact_retry",
       "sumeragi::test_chain::tests::world_state_tests::world_root_verification_preserves_original_capacity_refusal_and_exact_retry"]),
    m("HC83", "scheduler retirement: refund original controls before cancelling all registered waiters",
      ["sumeragi::driver::exec::producer_retry_tests::cancelling_and_dropping_scheduler_unlinks_all_waiters_before_original_refunds"]),
    m("HC84", "startup committed history: collapse original cold-read refusal into invalid configuration",
      ["kura::tests::startup_history_retains_original_cold_kura_refusal_and_exact_retry"]),
    m("HC85", "beacon: reuse authenticated shared session under a substituted current binding",
      ["beacon::session_owner::validated::tests::shared_authenticated_session_rechecks_every_current_external_binding"]),
    m("HC86", "native execution: retry an original local custody invariant instead of requiring recovery",
      ["sumeragi::executor::preparation::tests::original_local_custody_invariant_halts_worker_without_fee_result_or_quarantine",
       "sumeragi::certified_chain::funded_authority::tests::native_authority_prepaid_custody_errors_require_recovery"]),
    m("HC88", "beacon decoder: collapse original surviving decode scope refusal into invalid input",
      ["beacon::tests::session_decoder_preserves_actual_local_scope_without_invalidity_or_fabricated_pool"]),
    m("HC89", "credential decoder: reject original inherited-scope or physical allocation refusal",
      ["beacon::credential::tests::credential_decoder_captures_original_scope_before_unwind_and_retries_unchanged_bytes",
       "beacon::credential::tests::credential_decoder_physical_refusal_keeps_exact_allocator_cause_and_retries"]),
    m("HC90", "native journal: replace original block-control capacity refusal with invalid evidence",
      ["sumeragi::native_journal::tests::native_cursor_preserves_original_pool_refusal_and_retries_identical_prefix"]),
    m("HC91", "live DKG: reconstruct signature output only after the durable attempt claim and RNG",
      ["beacon::dkg_local_seat::ownership_tests::prepared_local_outputs_are_complete_before_randomness_at_four_and_thirty_one"]),
    m("HC92", "credential output: allocate a second whole secret frame after private extraction",
      ["beacon::credential::prepared_output::tests::prepared_credential_uses_exact_original_output_without_late_growth_at_four_and_thirty_one"]),
    m("HC96", "validation-fee permission guard: treat a failed protected registry read as unrestricted delegation",
      ["validation_fee::tests::permission_guard_tests::malformed_protected_registry_rejects_account_grant_before_permission_mutation"]),
    m("HC97", "validation-fee trigger permission guard: discard a recognized trigger payload decode error and permit delegation",
      ["validation_fee::tests::permission_guard_tests::trigger_permission_guard_tests::malformed_trigger_permission_rejects_account_grant_before_mutation"]),
    m("HC98", "native source publication: halt instead of reacquiring ordinary State publication",
      ["sumeragi::executor::preparation::tests::native_source_publication_change_retries_without_recovery_or_quarantine"]),
    m("HC99", "native source publication: replace the original local capacity refusal",
      ["block::valid::native_header_source_tests::native_local_refusal_after_source_publication_retains_original_capacity"]),
    m("HC100", "election rank: bind candidate selection to E+1 instead of the frozen E+2 target",
      ["sumeragi::epoch_election::tests::genuine_candidate_pools_choose_largest_equal_vote_committee"]),
    m("HC101", "committee readiness: one funded target substitutes for every frozen target seat",
      ["sumeragi::epoch_election::tests::prepared_boundary_readiness_requires_every_frozen_seat_custody"]),
    m("HC102", "committee readiness: target quorum substitutes for the complete signed readiness roster",
      ["sumeragi::epoch_election::tests::prepared_boundary_readiness_requires_every_frozen_seat_custody"]),
    m("HC103", "retention: demand fresh incumbent BLS publications for the retained authority generation",
      ["sumeragi::epoch_election::tests::frozen_boundary_refusal_returns_original_pool_and_does_not_need_fresh_incumbent_keys"]),
    m("HC889", "election: immediately redraw every unavailable seat in a cancelled preparation",
      ["sumeragi::epoch_election::tests::cancelled_preparation_defers_only_its_unavailable_seats"]),
    m("HC842", "committee readiness: publish a challenge with no remaining response block",
      ["state::validator_committee::tests::refusal::credentials_must_leave_a_full_seat_response_block"],
      causes=(ExpectedFailure("new credentials must leave a full block for seat readiness",
          "crates/iroha_core/src/state/validator_committee/tests/refusal.rs"),)),
    m("HC845", "committee readiness: restore a superseded cancellation after a fresh selection",
      ["state::validator_committee::tests::certified_missing_proof_requires_renewal_and_restore_checks_the_exact_seat"],
      causes=(ExpectedFailure("a new draw must supersede an earlier readiness suspension",
          "crates/iroha_core/src/state/validator_committee/tests.rs"),)),
    m("HC104", "DKG checkpoint: allow a foreign native clock to supply generation source authority",
      ["beacon::dkg_local_seat::checkpoint_authority::tests::signed_genesis_authority_keeps_original_wider_cutoff_and_authenticates_no_h1_result"]),
    m("HC108", "DKG checkpoint: extend the original signed genesis cutoff",
      ["beacon::dkg_local_seat::checkpoint_authority::tests::signed_genesis_authority_keeps_original_wider_cutoff_and_authenticates_no_h1_result"]),
    m("HC112", "DKG delivery restore: retire the original polynomial before its durable publication barriers",
      ["beacon::dkg_local_seat::restore::tests::actual_native_heads_restore_original_delivery_then_acceptance_without_signing_or_growth"]),
    m("HC113", "DKG acceptance restore: omit original signed capsule decryption and private component equality",
      ["beacon::dkg_local_seat::restore::tests::original_signed_capsule_relation_is_checked_before_any_accepted_owner_or_row_moves"]),
    m("HC114", "DKG aggregate authority: omit the actual finalized native-tip height binding",
      ["beacon::dkg_local_seat::aggregate::tests::aggregate_checked_context_refuses_nonfinal_native_tip_zero_intent_and_changed_original_checkpoint"]),
    m("HC115", "DKG aggregate production: erase original contributions and acknowledgments before durable handoff",
      ["beacon::dkg_local_seat::aggregate::tests::actual_native_h4_aggregate_stays_original_until_explicit_retirement_and_restores_small_owner"]),
    m("HC118", "native journal source: omit the original prepared source pool binding",
      ["sumeragi::native_journal::tests::source_tests::native_reader_rejects_foreign_prepared_source_pool_before_decode_or_control_admission"]),
    m("HC120", "signed evidence root: collapse original immutable-root JSON refusal into invalid input",
      ["sumeragi::evidence::tests::original_signed_evidence_root_scope_refusal_stays_local_and_retries_same_state",
       "sumeragi::evidence::tests::original_root_observation_refusal_keeps_pending_bytes_and_same_state_retry"]),
    m("HC121", "quantity source: replace original invocation dataspace with temporary fee-storage namespace",
      ["sumeragi::lanes::merge::tests::paid_quantity_source::paid_merged_lane_burn_keeps_original_nonuniversal_source",
       "state::output_capacity::producer::internal::root_scope_tests::original_invocation_capture_keeps_fee_storage_separate_and_rejects_call_lane_confusion"]),
    m("HC122", "lane registry: retain a retired historical ready store after its final reader closes",
      ["sumeragi::lanes::registry::tests::retired_historical_ready_store_releases_last_owner_after_completed_reader"]),
    m("HC123", "lane retirement: drop original pending read and publication owners before batch population",
      ["sumeragi::lanes::registry::tests::retired_ready_store_preserves_original_read_refusal_before_batch_population",
       "sumeragi::lanes::registry::tests::retired_ready_store_preserves_original_unfinished_publication_until_exact_retry",
       "sumeragi::lanes::store::retirement_probe_tests::retirement_pending_work_probe_retains_each_held_mutex_without_waiting"]),
    m("HC124", "lane opening: erase a historical join when its runtime recovery retires",
      ["sumeragi::lanes::registry::tests::historical_join_of_runtime_opening_retains_original_recovery_after_lane_retirement"]),
    m("HC125", "lane source tip: return cached height despite original read authentication failure or refusal",
      ["sumeragi::lanes::registry::tests::ready_tip_preserves_same_original_authentication_failure_without_reopening",
       "sumeragi::lanes::registry::tests::ready_tip_retains_original_pool_refusal_and_completed_read_until_normal_consumption"]),

    m("SC4", "consensus signing: use the retired generic BLS transcript",
      ["sumeragi::crypto::tests::consensus_signature_matches_dst_sig_fixture",
       "sumeragi::crypto::tests::production_consensus_suite_refuses_generic_and_nonallowlisted_signatures"]),
    m("HC126", "BLS admission: reuse a local key credential under a changed proof of possession",
      ["sumeragi::crypto::tests::repeated_exact_pop_admission_retains_original_credential",
       "sumeragi::crypto::tests::repeated_committee_admission_retains_owners_and_failed_batch_is_atomic"]),

    m("HC127", "Core Nexus snapshot: write retained runtime undo without its explicit present-value frame",
      ["state::tests::snapshot_runtime_requires_exact_retained_predecessor_and_roundtrips_both_cuts"]),
    m("HC130", "execution retry: discard original completed decoded proposal and reenter canonical decoding",
      ["sumeragi::executor::decoded_custody_tests::completed_decoded_retry_borrows_original_graph_without_canonical_reentry"]),
    m("HC131", "execution custody: accept a distinct same-source same-pool prepared signature control",
      ["sumeragi::executor::decoded_custody_tests::same_source_same_pool_distinct_prepared_signature_owner_is_refused_at_both_boundaries"]),

    m("HC128", "local payload: publish canonical wire before original-pool empty signature preparation",
      ["sumeragi::executor::local_signature_preparation_tests::original_local_payload_signature_refusal_keeps_job_and_exact_release_owner"]),

    m("HC129", "native validation: retry after a consuming unwind lost its original graph",
      ["sumeragi::executor::tests::consuming_validation_unwind_requires_recovery_after_original_owner_is_lost"]),
    m("HC133", "native lane finalizer: finish the output seal after original lane preparation refused",
      ["sumeragi::executor::validation_refusal_tests::original_lane_finalizer_refusal_returns_same_graph_before_seal_and_publishes_after_retry"]),
    m("HC134", "native witness handoff: promise retry after the original witness owner is absent or source-invalid",
      ["sumeragi::executor::validation_refusal_tests::validated_witness_guard_failure_requires_recovery_without_reexecuting_original_source"]),

    m("HC135", "borrowed transaction custody: deep-copy the original accepted entrypoint graph",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::native_amx_persisted_paid_borrowed_prepared_proof_clone_retains_original_graph_and_lifetime"]),

    m("HC136", "native lane admission: erase the original signer or sample finite-pool refusal",
      ["sumeragi::lanes::custody::tests::original_signer_pinning_refuses_then_retries_the_same_pool_and_stake_cut",
       "sumeragi::lanes::step::sample_owner_tests::sample_finalizer_refusal_preserves_exact_source_and_retry_funds_only_suffix"]),

    m("HC137", "Queue resident custody: refund original accepted residence before its last shared owner",
      ["queue::tests::resident_owner_tests::removed_pending_owner_retains_original_resident_credit_until_last_reader"]),

    m("HC138", "Queue cold custody: inspect absent resident owner without the original mutation fence",
      ["queue::tests::resident_owner_tests::cold_queue_retirement_holds_original_fence_until_first_admission_can_publish"]),

    m("HC139", "native root selection: rewalk executed ancestry for signed-genesis identity on each successor",
      ["sumeragi::executor::validation_refusal_tests::prepared_certificate_uses_bounded_signed_root_without_rewalking_execution_history",
       "sumeragi::executor::validation_refusal_tests::successor_context_uses_original_parent_and_bounded_signed_root_without_history_rewalk"]),

    m("HC140", "Queue payload lease: permit original inputs after a different committed State generation",
      ["queue::payload_leases::tests::pending_payload_lease_retires_on_actual_certified_state_publication"]),

    m("HC141", "Queue payload lease: adopt clear/readmission during the original selection",
      ["queue::payload_leases::tests::pending_payload_selection_cannot_adopt_clear_and_readmission_during_selection"]),

    m("HC872", "Queue payload lease: adopt a retired input handle under a new selection",
      ["queue::payload_leases::tests::pending_payload_selection_cannot_adopt_clear_and_readmission_during_selection"]),

    m("HC142", "Queue payload lease: lend original selected inputs through a different Queue",
      ["queue::payload_leases::tests::pending_payload_lease_uses_original_backing_and_retires_on_expiry_withdrawal_or_foreign_queue"]),

    m("HC143", "Queue payload lease: treat actual expired inputs as currently lendable",
      ["queue::payload_leases::tests::pending_payload_lease_uses_original_backing_and_retires_on_expiry_withdrawal_or_foreign_queue"]),

    m("HC144", "Queue payload lease: erase original capture admission refusal as absent work",
      ["queue::payload_leases::tests::pending_payload_lease_preserves_original_capacity_refusal_and_refuses_generation_wrap"]),

    m("HC145", "Queue payload lease: wrap the original admission high-water instead of latching refusal",
      ["queue::payload_leases::tests::pending_payload_lease_preserves_original_capacity_refusal_and_refuses_generation_wrap",
       "queue::payload_leases::tests::pending_payload_admission_exhaustion_refuses_before_input_publication"]),

    m("HC146", "State preverify: omit exact compiled native descriptor/key admission before dedup publication",
      ["state::state_preverify_backend_admission_tests::unsupported_retired_and_claimed_backends_fail_state_admission",
       "state::state_preverify_backend_admission_tests::native_compiled_descriptor_refusal_preserves_key_admission_and_original_retry"]),

    m("HC147", "native AMX record acquisition: erase the original ordinary-write pool refusal",
      ["sumeragi::amx::proof_tests::persisted_amx_original_read_retains_acquired_inode_and_exact_pool_through_decode_refusal"]),

    m("HC148", "native AMX record acquisition: drop the acquired original archive after decode refusal",
      ["sumeragi::amx::proof_tests::persisted_amx_original_read_retains_acquired_inode_and_exact_pool_through_decode_refusal"]),

    m("HC149", "native AMX leg decode: substitute a foreign pool for the actual execution owner",
      ["sumeragi::amx::native::tests::native_leg_decode_refuses_occupied_original_pool_before_any_copy_and_retries_exact_source"]),

    m("HC150", "native AMX Worker retry: retire the completed original leg and decoder controls",
      ["sumeragi::executor::amx_retry_tests::original_paid_amx_post_decode_refusal_retains_worker_leg_and_exact_retry"]),

    m("HC151", "native AMX Worker retry: accept a physically replaced original SignedBlock graph",
      ["sumeragi::executor::amx_retry_tests::completed_amx_worker_bank_refuses_replaced_source_parent_and_foreign_pool"]),

    m("HC152", "native AMX Worker retry: collapse distinct equal Prepare instruction occurrences",
      ["sumeragi::executor::amx_retry_tests::completed_amx_worker_bank_preserves_equal_occurrences_and_metadata_refusal"]),

    m("HC153", "State membership capture: substitute the committed view for the staged original successor",
      ["state::storage_transactions::authority::tests::original_publication_pair_matches_real_advance_replace_and_repeat"]),

    m("HC154", "State membership capture: retain the repeated tip in the original successor rollback",
      ["state::storage_transactions::authority::tests::original_publication_pair_matches_real_advance_replace_and_repeat"]),

    m("HC155", "State membership capture: lend a terminal prepared publication writer",
      ["state::storage_transactions::block::capture::publication_capture_phase_tests::original_membership_cut_refuses_started_published_unwind_and_completed_phases",
       "state::storage_transactions::block::detached_publication::publication_capture_phase_tests::detached_membership_cut_refuses_started_published_unwind_and_released_phases"]),

    m("HC156", "State membership capture: accept a refund scope belonging to another original pool",
      ["state::authority_registry::complete::transaction_membership::tests::original_membership_scope_partial_foreign_and_released_owners_refuse"]),

    m("HC157", "State membership capture: accept a prepared writer from foreign membership storage",
      ["state::authority_registry::complete::transaction_membership::tests::original_membership_scope_partial_foreign_and_released_owners_refuse"]),

    m("HC158", "State membership capture: accept a membership replacement beside an ordinary frozen World",
      ["state::authority_registry::complete::transaction_membership::tests::original_membership_scope_partial_foreign_and_released_owners_refuse"]),
    m("HC159", "native AMX outbound proof: discard the completed original graph after final namespace refusal",
      ["sumeragi::amx::proof_tests::persisted_amx_completed_proof_retains_exact_graph_through_final_namespace_refusal"]),
    m("HC160", "pending consensus penalty: erase the original physical compact-key allocator refusal",
      ["sumeragi::penalties::tests::pending_penalty_peer_key_allocator_refusal_preserves_original_source_and_retries"]),

    m("HC161", "AMX deadline publication: erase the original typed record resource refusal",
      ["sumeragi::amx::tests::amx_deadline_record_refusal_keeps_original_pending_state_and_typed_retry"]),

    m("HC162", "AMX deadline finalizer: turn local resource refusal into protocol rejection",
      ["block::valid::tests::amx_deadline_finalizer_preserves_exact_local_refusal_without_rejection"]),

    m("HC167", "native AMX Worker retry: bind immutable decoded legs to a stale State visibility publication",
      ["sumeragi::executor::amx_retry_tests::original_paid_amx_post_decode_refusal_retains_worker_leg_and_exact_retry"]),

    m("HC168", "retained State package read: reset cumulative traversal work on retry",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::retained_package_read_tests::original_package_read_same_limit_retry_preserves_monotonic_work_and_exact_source"]),
    m("HC169", "retained State package read: discard completed current positions on later undo allocation refusal",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::retained_package_read_tests::original_package_read_retains_completed_current_index_on_later_physical_refusal"]),
    m("HC170", "retained State reader retirement: report success while actual original readers remain",
      ["state::block_field::retained_read::tests::retained_field_readers_and_positions_refuse_thaw_without_a_writer_wait"]),
    m("HC171", "retained State group callback: return a result after the original State source changes",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::retained_musubi_group_tests::original_musubi_group_callback_state_publication_refuses_and_drops_exact_result"]),

    m("HC172", "retained State revision: accept equal staged allocations under the same predecessor",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::retained_musubi_group_tests::original_musubi_group_equal_same_predecessor_revision_substitution_retains_original_pair"]),
    m("HC173", "retained State Cell retirement: report success while actual original revision readers remain",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::retained_musubi_group_tests::original_musubi_group_revision_reader_refusal_retains_completed_tables_and_exact_scope"]),

    m("HC174", "retained State predecessor merge: select current instead of undo at an equal key",
      ["state::publication::retained_rows::predecessor::tests::retained_predecessor_ordered_merge_matches_exact_original_before_rows_in_both_modes"]),
    m("HC175", "retained State predecessor retry: discard completed descriptor backing and frontiers on later work refusal",
      ["state::publication::retained_rows::predecessor::tests::retained_predecessor_later_work_refusal_preserves_descriptor_heads_frontiers_and_pool"],
      causes=(ExpectedFailure("HC175 later work refusal must retain completed predecessor descriptors",
          "crates/iroha_core/src/state/publication/retained_rows/predecessor_tests.rs"),)),

    m("HC176", "retained semantic capture: discard original completed canonical rows on later local refusal",
      ["state::authority_registry::leaf::paired::retained_semantic::tests::retained_semantic_original_rows_and_cursor_survive_later_refusal"]),

    m("HC177", "retained State publication: discard successful Musubi validation on later writer refusal",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::retained_state_successful_musubi_validation_survives_late_writer_refusal"]),

    m("HC178", "retained State publication: discard successful live validation after universal scratch refuses",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::retained_state_live_musubi_success_survives_universal_capacity_refusal"]),

    m("HC179", "retained World cut: discard completed original tail after final shared control refusal",
      ["sumeragi::executor::publication_tests::original_worker_world_cut_retains_completed_tail_after_final_control_refusal"]),
    m("HC180", "verified evidence attribution: substitute a fresh pool for the original offender graph",
      ["sumeragi::evidence_history::lane::tests::lane_verified_offender_graph_refuses_occupied_original_pool_and_retries"]),
    m("HC181", "World evidence COW: recopy the original proof and offender graph instead of sharing its immutable body",
      ["sumeragi::evidence::lifecycle_tests::world_evidence_current_undo_and_cow_retain_original_proof_and_offender_allocations"]),
    m("HC182", "detached native AMX source: discard its original acquired archive frame on transfer",
      ["sumeragi::amx::proof_tests::persisted_amx_detached_source_keeps_original_frame_pool_and_retry_after_view_drop"]),
    m("HC183", "native Prepared publication: acknowledge the original commit without its durable outbound intent",
      ["sumeragi::executor::amx_intent_tests::original_paid_prepared_commit_captures_durable_intent_before_acknowledgement"]),
    m("HC184", "off-chain G1 status source: substitute the State execution pool for the original admitted query frame pool",
      ["smartcontracts::isi::tx::native_carrier_reader_tests::genesis_status_prefix_retains_original_admitted_pool_and_cumulative_refusal_work"]),
    m("HC185", "owned native AMX issuer: reopen the original archive descriptor after its first refused poll",
      ["query::native_receipts::amx_read::issuer_tests::owned_issuer_retains_first_refused_archive_descriptor_after_original_view_drop"]),
    m("HC186", "terminal native AMX source: discard acquired original frame after shared body-control refusal",
      ["query::native_receipts::amx_read::certification_tests::terminal_amx_raw_frame_survives_original_shared_shell_refusal"]),
    m("HC187", "original native slot: ignore captured start during same-inode relocation",
      ["kura::native_execution_read_tests::native_frame_original_start_refuses_same_inode_relocation_before_body_admission"]),
    m("HC188", "terminal native AMX selection: forget decoded original target after a later predecessor refusal",
      ["query::native_receipts::amx_read::certification_tests::terminal_amx_target_survives_original_later_gap_capacity_and_proof_retry"]),
    m("HC189", "native queue admission: omit original global driver wake",
      ["sumeragi::node::tests::queue_wake_tests::native_queue_admission_wakes_original_global_driver_after_empty"]),
    m("HC190", "native queue admission: omit original live lane runner wake",
      ["sumeragi::node::tests::queue_wake_tests::native_queue_admission_wakes_original_live_lane_after_empty"]),
    m("HC191", "native queue startup: omit early exclusive original-owner refusal",
      ["sumeragi::node::tests::queue_wake_tests::native_queue_owner_refuses_duplicate_prepared_start_and_requires_fresh_queue_restart"]),
    m("HC192", "native queue startup: omit cold reserved original-pool admission binding",
      ["queue::sumeragi_wake::tests::reserved_original_pool_refuses_foreign_resident_admission_before_allocation"]),
    m("HC193", "native queue startup: omit existing resident original-pool binding",
      ["sumeragi::node::tests::queue_wake_tests::native_queue_reservation_refuses_foreign_funded_pool_without_changing_original_pending"]),
    m("HC194", "native queue retirement: omit terminal admission refusal",
      ["sumeragi::node::tests::queue_wake_tests::native_queue_owner_refuses_duplicate_prepared_start_and_requires_fresh_queue_restart"]),
    m("HC195", "durable lane publication: omit original global merge wake",
      ["sumeragi::node::tests::queue_wake_tests::native_queue_admission_wakes_original_live_lane_after_empty"]),
    m("HC196", "durable lane merge source: omit original cold State pool binding",
      ["sumeragi::lanes::store::publication_tests::lane_merge_wake_binding_preserves_original_queue_and_pool_across_retry"]),
    m("HC197", "durable lane merge source: accept a foreign original Queue identity",
      ["sumeragi::lanes::store::publication_tests::lane_merge_wake_binding_preserves_original_queue_and_pool_across_retry"]),
    m("HC199", "completed certified lane payload: discard original source and output on same-scope build retry",
      ["sumeragi::executor::payload_owner::tests::completed_certified_lane_payload_keeps_original_output_across_same_scope_build_retry"]),
    m("HC201", "block-event execution source: repeat the completed genesis prefix under the original finite allowance",
      ["smartcontracts::isi::tx::native_carrier_reader_tests::event_carrier_reads_recent_certified_source_under_original_finite_work"]),
    m("HC202", "block-event State capture: spin across original publication instead of returning its actual release",
      ["state::event_carrier_tests::event_carrier_returns_from_original_writer_refusal_without_waiting"]),




    m("HC203", "status actor prelude: spin on original State publication instead of returning its local refusal",
      ["telemetry::tests::classified_status_tests::status_prelude_refuses_original_publication_before_service_deadline",
       "telemetry::tests::classified_status_tests::status_final_world_sample_refuses_publication_after_verified_chunk"]),
    m("HC204", "initial native AMX certification: discard the original genesis acquisition on constructor refusal",
      ["query::native_receipts::amx_read::issuer_tests::public_amx_initial_shell_refusal_retains_original_genesis_frame_without_reread"]),
    m("HC205", "authenticated genesis scope: repeat completed metadata decoding after canonical epoch validation",
      ["sumeragi::certified_chain::tests::signed_genesis_initialization_does_not_repeat_completed_scope_decode"]),

    m("HC206", "native carrier preflight: erase original cumulative durable metadata refusal",
      ["smartcontracts::isi::tx::native_carrier_reader_tests::full_prefix_carrier_preserves_original_cumulative_metadata_refusal",
       "smartcontracts::isi::tx::native_carrier_reader_tests::event_carrier_preserves_original_cumulative_metadata_refusal",
       "smartcontracts::isi::tx::native_carrier_reader_tests::bounded_native_extent_preserves_original_cumulative_metadata_refusal",
       "state::block_proofs::native_proof_reader_tests::native_block_proof_preserves_original_cumulative_metadata_refusal",
       "sumeragi::finality::compact_source::tests::compact_source_preserves_original_cumulative_metadata_refusal_before_body_io"]),

    m("HC207", "restricted home admission: omit original authenticated private-root binding",
      ["smartcontracts::isi::domain::isi::private_root_home_tests::restricted_home_requires_original_private_root_not_global_missing_or_foreign_scope"]),
    m("HC208", "restricted private home admission: omit both original captured route coordinates",
      ["smartcontracts::isi::domain::isi::private_root_home_tests::original_private_home_requires_both_exact_captured_routes"]),
    m("HC209", "restricted private home admission: omit canonical original physical geometry",
      ["smartcontracts::isi::domain::isi::private_root_home_tests::original_private_home_requires_canonical_single_root_geometry"]),
    m("HC210", "finite finality interval: discard completed original prefix between consecutive outputs",
      ["sumeragi::finality::proof_reader_tests::finite_finality_interval_under_original_codec_checks_each_real_quorum_once"]),
    m("HC211", "finite finality interval: omit final original raw source join",
      ["sumeragi::finality::interval::tests::finite_interval_rejects_earlier_real_qc_changed_after_verification_before_publication"]),
    m("HC212", "finite finality interval: omit original deadline and cancellation stop",
      ["sumeragi::finality::interval::tests::finite_interval_stop_retires_real_original_cursor_without_next_native_read"]),
    m("HC213", "portable proof destination: omit actual original compact public-key backing charge",
      ["sumeragi::finality::proof_destination::tests::original_proof_destination_charges_each_actual_compact_key_before_clone_and_refunds"]),
    m("HC214", "finite finality State source: omit final one-shot captured-generation membership join",
      ["state::finality_proof_interval::tests::interval_post_read_writer_refusal_retires_response_and_preserves_original_release"]),

    m("HC215", "native AMX original policy: discard completed signed policy on metadata refusal retry",
      ["query::native_receipts::amx_read::issuer_tests::public_amx_signed_policy_retains_completed_npos_stage_on_metadata_refusal"]),
    m("HC216", "native execution tip restore: erase original history deferral into a schema rejection",
      ["state::native_execution_tip::tests::restore_preserves_original_pool_refusal_release_and_same_source_retry",
       "state::native_execution_tip::tests::restore_preserves_cumulative_prefix_decode_refusal_and_same_source_retry"]),
    m("HC217", "restarted native Prepared intent: omit final original namespace join after instruction admission",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::restarted_paid_intent_delivers_exact_native_prepared_relay_and_refunds_original_pool",
       "sumeragi::amx::native::tests::paid_borrowed_custody::restarted_paid_intent_final_namespace_refusal_retains_exact_funded_instruction_until_original_retry"]),
    m("HC218", "restarted native Prepared intent: omit authenticated full-witness completeness before delivery",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::restarted_paid_intent_refuses_authenticated_row_subset_before_any_delivery"]),
    m("HC219", "returned native AMX context: replace original-pool retained graph with the uncharged epoch clone",
      ["sumeragi::amx::native::tests::returned_context::native_amx_returned_global_context_keeps_every_original_graph_charge_until_retirement"]),

    m("HC220", "Core upload account key: erase original decoder refusal into a terminal diagnostic",
      ["state::account_key_refusal_tests::upload_account_key_preserves_original_refusal_fields_scope_and_same_source_retry"]),

    m("HC221", "Fallible World construction: restore expect on the original shared initializer result",
      ['state::world_construction_tests::world_constructor_registration_refusal_is_fallible_and_retries_original_source',
       'state::world_construction_tests::world_constructor_record_refusal_is_fallible_and_retries_original_source',
       'state::world_construction_tests::world_constructor_rejects_malformed_kaigi_without_panicking']),

    m("HC222", "partial native AMX Worker decode: retire original controls and completed prefix after refusal",
      ["sumeragi::executor::amx_retry_tests::partial_amx_worker_leg_refusal_retains_original_controls_and_release_wait",
       "sumeragi::executor::amx_retry_tests::partial_amx_worker_leg_refusal_retains_completed_source_prefix_without_reallocation"]),

    m("HC223", "original AMX Worker replay: omit resumption of a preceding parked original occurrence",
      ["sumeragi::executor::amx_retry_tests::rejected_amx_worker_occurrence_retains_source_prefix_and_replays_before_later_partial_occurrence"]),

    m("HC224", "native pulse demand: treat a committed Parliament slot row as mandatory control",
      ["sumeragi::epoch_beacon::producer::tests::execution_tests::pending_parliament_slots_create_no_native_control_demand_and_never_block_unrelated_work"]),

    m("HC225", "SCCP outbound: ignore the committed parent degradation run",
      ["smartcontracts::isi::sccp::outbound::tests::degraded_parent_refuses_before_money_nonce_or_leaf_and_recovers"]),
    m("HC226", "SCCP rotation X: certify the successor generation at the outgoing height",
      ["smartcontracts::isi::sccp::hook::tests::native_heartbeat_certificate_keeps_outgoing_generation_then_uses_successor"]),
    m("HC227", "SCCP G7: end the old generation at recovery time instead of the authenticated parent time",
      ["smartcontracts::isi::sccp::generations::tests::resync_uses_real_native_parent_time_then_boundary_rotates_again"]),
    m("HC228", "SCCP A1: omit the original parent anchor append including degraded heights",
      ["smartcontracts::isi::sccp::hook::tests::degraded_hook_still_appends_original_parent_anchor_and_recovers_without_rotation"]),
    m("HC229", "SCCP S0: advance liability by the full halt duration instead of the bounded increment",
      ["smartcontracts::isi::sccp::hook::tests::begin_block_clamps_halt_time_using_original_native_parent"]),
    m("HC230", "SCCP G6: resolve frozen registration tenure at execution height instead of generation start",
      ["smartcontracts::isi::sccp::generations::tests::handoff_resolves_original_registration_for_successor_tenure_and_freezes_it"]),
    m("HC231", "SCCP height custody: substitute an unfunded canonical graph for the original retained schedule",
      ["smartcontracts::isi::sccp::height::tests::height_capture_preserves_original_graph_without_admission_at_full_pool"]),

    m("HC232", "terminal native verification custody: discard retained receipt/result slots after late refusal",
      ["sumeragi::certified_chain::terminal_selection::tests::terminal_target_result_slot_refusal_keeps_original_wait_and_refunds_on_cancel",
       "sumeragi::certified_chain::terminal_selection::tests::terminal_gap_result_slot_refusal_keeps_original_wait_and_refunds_on_cancel"],
      causes=tuple(ExpectedFailure("a late terminal result refusal must retain its earlier receipt slot instead of self-waking",
          "crates/iroha_core/src/sumeragi/certified_chain/terminal_selection/tests.rs") for _ in range(2))),

    m("HC233", "native cursor initialization: discard original acquisition and verification slots after refusal",
      ["sumeragi::finality::cursor::tests::native_cursor_genesis_result_slot_refusal_retains_original_source_until_release"]),
    m("HC234", "native cursor successor: discard original output, acquisition and verification slots after refusal",
      ["sumeragi::finality::cursor::tests::native_cursor_successor_result_slot_refusal_retains_original_source_until_release"]),
    m("HC235", "native cursor final projection: discard original output and source owners after late refusal",
      ["sumeragi::finality::cursor::tests::native_cursor_output_shell_refusal_retains_projection_and_observes_new_tip"]),
    m("HC236", "native cursor checkpoint preparation: discard partial proof, envelope and checkpoint after refusal",
      ["sumeragi::finality::cursor::tests::native_cursor_pending_last_key_refusal_retains_original_graph_and_release",
       "sumeragi::finality::cursor::tests::native_cursor_pending_envelope_refusal_retains_original_graph_and_release",
       "sumeragi::finality::cursor::tests::native_cursor_pending_checkpoint_refusal_retains_original_graph_and_release"]),
    m("HC986", "native cursor typed coherence: report a superseded cut without its durable journal tip",
      ["sumeragi::finality::cursor::tests::superseded_cut_requires_the_durable_journal_tip_beneath_a_strictly_newer_count"]),
    m("HC237","SCCP control cause: substitute proposal ID for the exact enacting certificate ID",
      ["smartcontracts::isi::world::isi::tests::sccp_enactment_component_binds_exact_certificate_and_complete_pause_state"]),
    m("HC238", "SCCP control recorder: omit the actual active destination fast-pause expiry",
      ["smartcontracts::isi::world::isi::tests::sccp_enactment_component_binds_exact_certificate_and_complete_pause_state"]),
    m("HC239", "native epoch construction: leak the original ledger after partial payload unwind",
      ["sumeragi::epoch_election::owned::tests::partial_epoch_committee_unwind_refunds_retired_nested_backing"]),
    m("HC250", "SCCP G6 resolves liability outside the canonical global election lane",
      ["smartcontracts::isi::sccp::generations::tests::global_member_binding_ignores_participant_staking_registration"]),
    m("HC251", "SCCP destination clearance traverses already cleared generation history",
      ["smartcontracts::isi::sccp::generations::tests::destination_clearance_visits_only_bounded_pending_index_after_cleared_history"]),


    m('HC240', 'SCCP retained fast Taira pause: omit the active network hold from original consumers',
      ['smartcontracts::isi::sccp::outbound::tests::record_obeys_fast_pause_network_revision_and_exact_expiry_without_effects', 'smartcontracts::isi::sccp::settle::tests::taira_fast_pause_holds_inbound_only_without_losing_proof_money_or_retry', 'smartcontracts::isi::sccp::settle::tests::taira_fast_pause_keeps_void_refund_pending_without_stranding_or_moving_money']),
    m('HC241', 'SCCP retained destination pause: omit the active exact-revision outbound hold',
      ['smartcontracts::isi::sccp::outbound::tests::record_obeys_fast_pause_network_revision_and_exact_expiry_without_effects']),
    m('HC242', 'SCCP committed pause time: substitute the executing timestamp for the original native prefix',
      ['smartcontracts::isi::sccp::hold::tests::committed_pause_time_binds_original_native_prefix_and_ignores_executing_header']),
    m('HC243', 'SCCP eligibility: replace original pre-block facts with the executing writes',
      ['smartcontracts::isi::sccp::eligibility_tests::original_eligibility_preimages_survive_siblings_rollback_and_replacement']),

    m('HC244', 'Network failure-fee settlement: swallow the original local execution deferral as a completed rejection',
      ['state::output_capacity::producer::tests::network::fees::sccp_failure_fee_decoder_refusal_keeps_original_deferral_and_retry', 'state::output_capacity::producer::tests::network::fees::ordinary_failure_fee_decoder_refusal_keeps_original_deferral_and_retry', 'state::output_capacity::producer::tests::network::penalties::refusal::fee_decoder_refusal_after_actual_ballot_penalty_rolls_back_and_retries_once']),
    m('HC245', 'Network ballot-penalty settlement: swallow the original local execution deferral as a completed rejection',
      ['state::output_capacity::producer::tests::network::penalties::refusal::actual_ballot_penalty_decoder_refusal_keeps_original_deferral_and_retry']),
    m('HC246', 'SCCP fast-pause lifecycle: omit Global G4 expiry cleanup after enactments',
      ['smartcontracts::isi::sccp::read::native::control_producer_tests::lapse_tests::native_fast_pause_lapse_uses_exact_time_and_preserves_parliament_confirmation', 'smartcontracts::isi::sccp::read::native::control_producer_tests::lapse_tests::native_fast_pause_lapse_cancellation_keeps_original_record_and_retries_once'],
      causes=(
          ExpectedFailure('the first native block at expiry must remove the original fast-pause record', 'crates/iroha_core/src/smartcontracts/isi/sccp/read/native/control_producer_tests/lapse_tests.rs'),
          ExpectedFailure('the original native execution must stage lapse before publication', 'crates/iroha_core/src/smartcontracts/isi/sccp/read/native/control_producer_tests/lapse_tests.rs'),
      )),

    m('HC247', 'Payload producer retry: erase the original resource refusal at the driver boundary',
      ['sumeragi::executor::publication_tests::original_lane_policy_proposal_refusal_retains_worker_owner_and_exact_queued_retry', 'sumeragi::executor::publication_tests::original_staking_payload_worker_retains_pool_refusal_and_exact_queued_retry'],
      causes=(
          ExpectedFailure('original lane policy refusal must reach the driver as a typed deferral', 'crates/iroha_core/src/sumeragi/executor_publication_tests.rs', worker_thread="sumeragi-publication-test", join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs", join_message="publication worker fixture: Any { .. }"),
          ExpectedFailure('original staking capacity must reach the driver as a typed deferral', 'crates/iroha_core/src/sumeragi/executor_publication_tests.rs', worker_thread="sumeragi-publication-test", join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs", join_message="publication worker fixture: Any { .. }"),
      )),

    m("HC248", "Native parent-service retry: drop the original source and authority preparation on refusal",
      ['sumeragi::executor::parent_service_custody_tests::parent_service_validation_retains_original_receipts_without_waking_its_own_retry', 'sumeragi::executor::parent_service_custody_tests::parent_service_assembly_retains_original_parent_and_queue_before_capacity_retry'],
      causes=(
          ExpectedFailure('parent-service validation keeps original receipts instead of refunding its own waiter', 'crates/iroha_core/src/sumeragi/executor_parent_service_custody_tests.rs', worker_thread="sumeragi-publication-test", join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs", join_message="publication worker fixture: Any { .. }"),
          ExpectedFailure('parent-service assembly retains original receipt charges at first refusal', 'crates/iroha_core/src/sumeragi/executor_parent_service_custody_tests.rs', worker_thread="sumeragi-publication-test", join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs", join_message="publication worker fixture: Any { .. }"),
      )),

    m("HC249", "Native successor authority: relabel impossible prepaid custody as active pool capacity",
      ["sumeragi::certified_chain::funded_authority::tests::native_authority_prepaid_custody_errors_require_recovery"],
      causes=(ExpectedFailure("prepaid authority custody violations must require recovery",
          "crates/iroha_core/src/sumeragi/certified_chain/funded_authority/tests.rs"),)),

    m("HC252", "Native commit retry: keep callback-delayed polling while original execution writers remain retained",
      ["sumeragi::executor::payload_owner::tests::retained_partial_payload_idle_expiry_wakes_original_commit_with_live_execution"],
      causes=(ExpectedFailure("actual original-pool retirement permits the same committed head to retry",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),

    m("HC265", "Direct payment replay: charge another execution fee for an already consumed business identity",
      ["executor::settlement_replay::tests::direct_payment_replay_two_carriers_charge_once_and_recover_after_certified_restart"],
      causes=(ExpectedFailure("same direct payment identity charges one execution fee across distinct carriers",
          "crates/iroha_core/src/executor/settlement_replay_tests.rs"),)),

    m("HC345", "Queue SCCP classification: acquire committed history for ordinary nonexempt work",
      ["queue::tests::ordinary_sccp_admission_needs_no_history_but_exempt_shapes_bind_original_time"],
      causes=(ExpectedFailure("ordinary fee-paying work has no SCCP committed-history dependency",
          "crates/iroha_core/src/queue/current_admission_tests.rs"),)),

    m("HC348", "Lane registry retirement and recovery: notify the original pool under its registry lock",
      ['sumeragi::lanes::registry::tests::original_runtime_opening_explicit_retirement_refunds_after_registry_unlock',
       'sumeragi::lanes::registry::tests::original_runtime_opening_applied_retirement_refunds_after_registry_unlock',
       'sumeragi::lanes::registry::tests::original_runtime_opening_recovery_refunds_after_registry_unlock',
       'sumeragi::lanes::registry::tests::original_runtime_retirement_refunds_after_registry_and_runner_unlock'],
      causes=tuple(ExpectedFailure(cause, "crates/iroha_core/src/sumeragi/lanes/registry/tests.rs")
          for cause in [
              *(["original lane store refund must run after the registry lock releases"] * 3),
              "original lane retirement refund must wait for both registry and runner unlock",
          ])),

    m("HC863", "Staking policy: accept an initialized snapshot without a signed policy",
      ["resource_coherence::tests::staking_successor_requires_the_original_policy_even_without_positions"],
      causes=(ExpectedFailure("a restored positive height must carry its own staking policy",
                              "crates/iroha_core/src/resource_coherence/tests.rs"),)),
    m("HC864", "Staking policy: publish a reduction without checking retained positions",
      ["smartcontracts::isi::staking::tests::staking_successor_share_cap_rejects_overbooked_positions"],
      causes=(ExpectedFailure("lowering the share limit must reject the overbooked final overlay",
                              "crates/iroha_core/src/smartcontracts/isi/staking_committed_policy_tests.rs"),)),
    m("HC865", "Staking policy: skip later deposits and withdrawals after a sibling reduction",
      ["smartcontracts::isi::staking::tests::staking_successor_pending_cap_rejects_excess_withdrawals"],
      causes=(ExpectedFailure("later withdrawals must fit the earlier sibling's pending limit",
                              "crates/iroha_core/src/smartcontracts/isi/staking_committed_policy_tests.rs"),)),
    m("HC399", "Root fee policy: permit post-genesis currency or sponsor custody replacement",
      ["executor::settlement_replay::tests::paid_root_fee_identity_updates_are_rejected_without_replacing_committed_custody"],
      causes=(ExpectedFailure("paid policy update must retain immutable currency and sponsor custody", "crates/iroha_core/src/executor/settlement_replay_tests.rs"),)),
    m("HC836", "Genesis: accept a matching Nexus context despite execution policy drift",
      ["sumeragi::test_chain::tests::native_publication_tests::keyed_genesis_refuses_local_tle_policy_drift_before_publication"],
      causes=(ExpectedFailure("signed genesis must refuse changed TLE policy before publication",
                              "crates/iroha_core/src/sumeragi/test_chain/native_publication_tests.rs"),)),
    m("HC837", "Genesis: commit local catalog annotations in the manifest State cell",
      ["sumeragi::test_chain::tests::native_publication_tests::keyed_genesis_ignores_local_lane_presentation"],
      causes=(ExpectedFailure("lane presentation must not change keyed H1",
                              "crates/iroha_core/src/sumeragi/test_chain/native_publication_tests.rs"),)),
    m("HC398", "Root fee policy: permit duplicate original genesis policy slots",
      ["block::valid::native_genesis_policy_tests::native_h1_rejects_missing_or_duplicate_original_root_fee_slots"],
      causes=(ExpectedFailure("native H1 must refuse missing or duplicate original root fee slots", "crates/iroha_core/src/block/native_genesis_policy.rs"),)),

    m("HC397", "Root fee policy: refresh execution charges from same-block parameter writes",
      ["executor::settlement_replay::tests::committed_fee_update_uses_predecessor_for_entire_block_and_survives_replay"],
      causes=(ExpectedFailure("every transaction in the policy-update block must use predecessor fees", "crates/iroha_core/src/executor/settlement_replay_tests.rs"),)),
    m("HC396", "Root fee policy: retain process-local monetary schedule instead of committed projection",
      ["executor::settlement_replay::tests::committed_global_fee_policy_prevents_local_schedule_rejecting_payment", "executor::settlement_replay::tests::committed_global_fee_policy_prevents_local_schedule_changing_paid_receipt"],
      causes=(ExpectedFailure("a node-local schedule cannot reject the same authorized payment", "crates/iroha_core/src/executor/settlement_replay_tests.rs"), ExpectedFailure("the exact same input must publish the same monetary receipt", "crates/iroha_core/src/executor/settlement_replay_tests.rs"))),

    m("HC352", "Geometry claim release: wake original watch callbacks under physical publication owners",
      ['kura::lane_geometry::tests::original_watch_release_tests::original_geometry_captured_rollback_watch_follows_physical_cleanup', 'kura::lane_geometry::tests::original_watch_release_tests::original_geometry_applied_rollback_watch_follows_physical_cleanup', 'kura::lane_geometry::tests::original_watch_release_tests::original_geometry_catalog_watch_follows_physical_cleanup', 'kura::lane_geometry::tests::original_watch_release_tests::original_geometry_pure_drop_watch_follows_physical_cleanup', 'kura::lane_geometry::tests::original_watch_release_tests::original_geometry_partial_error_watch_follows_physical_cleanup', 'kura::lane_geometry::tests::original_watch_release_tests::original_geometry_unwind_watch_follows_physical_cleanup', 'state::tests::geometry_completion_tests::original_watch_release_tests::original_geometry_watch_follows_direct_state_completion', 'state::tests::geometry_completion_tests::original_watch_release_tests::original_geometry_watch_follows_all_state_sibling_owners', 'state::tests::geometry_completion_tests::original_watch_release_tests::original_geometry_watch_follows_all_state_sibling_unwind', 'kura::lane_geometry::tests::original_watch_release_tests::original_geometry_capture_error_watch_follows_physical_cleanup', 'kura::lane_geometry::tests::original_watch_release_tests::original_geometry_capture_unwind_watch_follows_physical_cleanup'],
      causes=tuple(ExpectedFailure('original geometry watch must wait for all physical owners', path)
          for path in ['crates/iroha_core/src/kura/lane_geometry_tests/08_raw_attempt.rs', 'crates/iroha_core/src/kura/lane_geometry_tests/08_raw_attempt.rs', 'crates/iroha_core/src/kura/lane_geometry_tests/08_raw_attempt.rs', 'crates/iroha_core/src/kura/lane_geometry_tests/08_raw_attempt.rs', 'crates/iroha_core/src/kura/lane_geometry_tests/08_raw_attempt.rs', 'crates/iroha_core/src/kura/lane_geometry_tests/08_raw_attempt.rs', 'crates/iroha_core/src/state/geometry_completion_tests.rs', 'crates/iroha_core/src/state/geometry_completion_tests.rs', 'crates/iroha_core/src/state/geometry_completion_tests.rs', 'crates/iroha_core/src/kura/lane_geometry_tests/08_raw_attempt.rs', 'crates/iroha_core/src/kura/lane_geometry_tests/08_raw_attempt.rs'])),

    m("HC355", "Native frame reads: notify original physical waiters under sibling storage fences",
      ['kura::native_frame_release_tests::original_native_frame_metadata_success_notifies_after_storage_fences', 'kura::native_frame_release_tests::original_native_frame_metadata_absence_notifies_after_storage_fences', 'kura::native_frame_release_tests::original_native_frame_metadata_refusal_notifies_after_storage_fences', 'kura::native_frame_release_tests::original_native_frame_body_success_notifies_after_storage_fences', 'kura::native_frame_release_tests::original_native_frame_body_refusal_notifies_after_storage_fences', 'kura::native_frame_release_tests::original_native_frame_partial_refusals_retain_exact_storage_errors', 'kura::native_frame_release_tests::original_native_frame_unwind_notifies_after_each_acquired_prefix'],
      causes=tuple(ExpectedFailure('original native frame notice must wait for every storage fence',
          'crates/iroha_core/src/kura/native_frame_release_tests.rs') for _ in range(7))),

    m("HC356", "Recovery capacity: notify original physical waiters before sibling fences and refusal accounting retire",
      ['kura::capacity_release_tests::original_capacity_recovery_success_notifies_after_final_accounting', 'kura::capacity_release_tests::original_capacity_restore_success_notifies_after_final_accounting', 'kura::capacity_release_tests::original_capacity_recovery_capacity_refusal_notifies_after_invalidation', 'kura::capacity_release_tests::original_capacity_recovery_prune_refusal_notifies_after_invalidation', 'kura::capacity_release_tests::original_capacity_recovery_canonical_refusal_notifies_after_invalidation', 'kura::capacity_release_tests::original_capacity_recovery_accounting_refusal_notifies_after_invalidation', 'kura::capacity_release_tests::original_capacity_recovery_unwind_notifies_after_each_acquired_prefix'],
      causes=tuple(ExpectedFailure('original capacity recovery notice must follow all fences and final accounting',
          'crates/iroha_core/src/kura/capacity_release_tests.rs') for _ in range(7))),

    m("HC357", "Durable append: notify original physical waiters beneath enclosing writer and sibling fences",
      ['kura::tests::original_durable_release_tests::original_durable_append_notifies_after_every_storage_fence', 'kura::tests::original_durable_release_tests::original_durable_retry_notifies_after_every_storage_fence', 'kura::tests::original_durable_release_tests::original_durable_refusal_notifies_after_every_storage_fence', 'kura::tests::original_durable_release_tests::original_durable_debug_append_notifies_after_outer_writer_retires'],
      causes=tuple(ExpectedFailure('original durable publication notice must wait for every storage fence',
          'crates/iroha_core/src/kura/tests/15_remaining_physical_writer_tests.rs') for _ in range(4))),

    m("HC358", "Retained FASTPQ artifacts: notify original physical waiters beneath sibling storage fences",
      ['kura::fastpq_artifact_store::original_release_tests::original_artifact_persist_success_notifies_after_storage_fences', 'kura::fastpq_artifact_store::original_release_tests::original_artifact_exact_retry_notifies_after_storage_fences', 'kura::fastpq_artifact_store::original_release_tests::original_artifact_quota_refusal_notifies_after_storage_fences', 'kura::fastpq_artifact_store::original_release_tests::original_artifact_content_conflict_notifies_after_storage_fences', 'kura::fastpq_artifact_store::original_release_tests::original_artifact_read_success_notifies_after_storage_fences', 'kura::fastpq_artifact_store::original_release_tests::original_artifact_read_refusals_retain_exact_errors_and_bytes', 'kura::fastpq_artifact_store::original_release_tests::original_artifact_partial_refusals_retain_exact_storage_errors', 'kura::fastpq_artifact_store::original_release_tests::original_artifact_unwind_notifies_after_each_acquired_prefix', 'kura::fastpq_artifact_store::original_release_tests::original_producer_read_success_and_absence_notify_after_storage_fences'],
      causes=tuple(ExpectedFailure('original FASTPQ artifact notice must wait for every storage fence',
          'crates/iroha_core/src/kura/fastpq_artifact_release_tests.rs') for _ in range(9))),

    m("HC359", "Queued diagnostics: notify original physical waiters before outer fences and retry queues retire",
      ['kura::original_queued_sidecar_release_tests::original_direct_pipeline_success_notifies_after_outer_prune', 'kura::original_queued_sidecar_release_tests::original_direct_pipeline_io_refusal_retains_exact_bytes', 'kura::original_queued_sidecar_release_tests::original_queued_pipeline_writer_notifies_after_outer_prune', 'kura::original_queued_sidecar_release_tests::original_queued_fastpq_writer_notifies_after_attachment_publication', 'kura::original_queued_sidecar_release_tests::original_queued_fastpq_retry_and_exhaustion_finalize_before_notice', 'kura::original_queued_sidecar_release_tests::original_queued_fastpq_hash_refusal_retains_exact_bytes', 'kura::original_queued_sidecar_release_tests::original_standalone_fastpq_flush_notifies_after_retry_queue_finalizes', 'kura::original_queued_sidecar_release_tests::original_queued_sidecar_unwind_notifies_after_each_acquired_prefix'],
      causes=tuple(ExpectedFailure('original queued sidecar notice must follow outer fences and finalized queues',
          'crates/iroha_core/src/kura/queued_sidecar_release_tests.rs') for _ in range(8))),

    m("HC360", "Emergency Fast startup reads: notify original physical waiters beneath sibling storage fences",
      ['kura::tests::original_snapshot_release_tests::original_snapshot_boundary_empty_notifies_after_storage_fences', 'kura::tests::original_snapshot_release_tests::original_snapshot_boundary_native_hash_notifies_after_storage_fences', 'kura::tests::original_snapshot_release_tests::original_snapshot_mapping_empty_notifies_after_storage_fences', 'kura::tests::original_snapshot_release_tests::original_snapshot_mapping_native_bytes_notifies_after_storage_fences', 'kura::tests::original_snapshot_release_tests::original_snapshot_mapping_height_refusal_retains_exact_journals', 'kura::tests::original_snapshot_release_tests::original_snapshot_corrupt_journal_refusal_retains_exact_error_and_bytes', 'kura::tests::original_snapshot_release_tests::original_snapshot_partial_refusals_preserve_storage_and_mode_errors', 'kura::tests::original_snapshot_release_tests::original_snapshot_unwind_notifies_after_each_acquired_prefix'],
      causes=tuple(ExpectedFailure('original snapshot boundary notice must wait for all storage fences',
          'crates/iroha_core/src/kura/tests/snapshot_release_tests.rs') for _ in range(8))),

    m("HC361", "Physical inventory reconciliation: wake original callbacks before outer fences and final family accounting",
      ['kura::original_inventory_release_tests::original_inventory_absent_artifacts_publish_before_source_notice', 'kura::original_inventory_release_tests::original_inventory_retained_artifacts_publish_exact_counts_before_notice', 'kura::original_inventory_release_tests::original_inventory_artifact_refusal_invalidates_every_family_before_notice', 'kura::original_inventory_release_tests::original_inventory_tree_refusal_invalidates_every_family_before_notice', 'kura::original_inventory_release_tests::original_inventory_busy_owner_refusal_invalidates_before_prefix_notice', 'kura::original_inventory_release_tests::original_inventory_acquired_prefix_refusal_invalidates_before_notice', 'kura::original_inventory_release_tests::original_inventory_unwind_notifies_after_each_acquired_prefix'],
      causes=tuple(ExpectedFailure('original inventory notice must follow all fences and final family accounting',
          'crates/iroha_core/src/kura/inventory_release_tests.rs') for _ in range(7))),

    m("HC362", "Completed recovery: substitute optional or cached capacity accounting for durable journal authentication",
      ['kura::capacity_release_tests::original_capacity_recovery_canonical_refusal_notifies_after_invalidation', 'kura::capacity_release_tests::original_capacity_recovery_cached_boundary_cannot_mask_corrupt_journals', 'kura::capacity_release_tests::original_capacity_recovery_poisoned_boundary_cannot_publish_accounting'],
      causes=tuple(ExpectedFailure("original capacity recovery notice must follow all fences and final accounting",
          "crates/iroha_core/src/kura/capacity_release_tests.rs") for _ in range(3))),

    m("HC363", "Native lane evidence: recapture an instance namespace or skip its original late custody join",
      ['sumeragi::evidence_history::lane::tests::lane_proof_original_namespace_survives_funded_refusal_and_identical_replacement', 'sumeragi::evidence_history::lane::tests::completed_lane_proof_rejoins_original_namespace_before_attribution', 'sumeragi::lanes::evidence::frame::tests::funded_lane_frame_late_namespace_refusal_retains_completed_original_body'],
      causes=(ExpectedFailure("original native lane namespace must remain retained",
          "crates/iroha_core/src/sumeragi/evidence_history/lane/tests.rs"),
          ExpectedFailure("original native lane namespace must remain retained",
          "crates/iroha_core/src/sumeragi/evidence_history/lane/tests.rs"),
          ExpectedFailure("original native lane namespace must remain retained",
          "crates/iroha_core/src/sumeragi/lanes/evidence/frame/tests.rs"))),

    m("HC366", "SNS native maintenance: publish failed renewal witness outside its child owner",
      ['sns::native_maintenance_tests::original_sns_late_fee_refusal_drops_witness_before_retry_metadata'],
      causes=(ExpectedFailure('original SNS late refusal must drop its prepared witness before retry metadata', "crates/iroha_core/src/sns/native_maintenance_tests.rs"),)),

    m("HC367", "SNS native maintenance: select total native E after retail has retained its share",
      ['retail_fee_tests::original_time_sns_sweep_uses_only_capacity_left_by_exact_retail_prefix'],
      causes=(ExpectedFailure('native capacity deferral must preserve the exact unselected renewal', "crates/iroha_core/src/retail_fee_tests.rs"),)),

    m("HC368", "Frozen semantic capture: repeat completed selector work after a later grant refusal",
      ['state::authority_registry::leaf::paired::retained_semantic::tests::ordinal_encoder_admits_count_before_backing_and_retains_refused_planning_work'],
      causes=(ExpectedFailure('completed selector must survive insufficient cumulative grants',
          "crates/iroha_core/src/state/authority_registry/leaf/paired/retained_semantic_tests.rs"),)),

    m("HC369", "Retained semantic capture: repeat completed sort geometry after a later grant refusal",
      ['state::authority_registry::leaf::paired::retained_semantic::tests::retained_sort_geometry_survives_exact_cumulative_work_refusal'],
      causes=(ExpectedFailure('completed sort geometry must survive insufficient cumulative grants',
          "crates/iroha_core/src/state/authority_registry/leaf/paired/retained_semantic_tests.rs"),)),

    m("HC370", "Original Musubi lookup: forget paid comparison while its native row reborrow refuses",
      ["state::publication::retained_rows::lookup::tests::retained_lookup_keeps_paid_geometry_and_comparison_across_native_refusal"],
      causes=(ExpectedFailure("original comparison admission must survive native reborrow refusal",
          "crates/iroha_core/src/state/publication/retained_rows/lookup/tests.rs"),)),

    m("HC371", "Original Musubi scheduling: retry native reads before retained minimum demand is covered",
      ["state::publication::retained_musubi_group::retry_tests::retry_demand_waits_without_granting_charging_or_forgetting_the_original_field"],
      causes=(ExpectedFailure("retained retry demand must wait for independently granted work",
          "crates/iroha_core/src/state/publication/retained_musubi_group.rs"),)),

    m("HC372", "Original State capture grants: reconstruct cumulative allowance from consumed work",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::retained_musubi_group_tests::semantic_tests::configured_work_grants_accumulate_independently_of_consumed_source_work"],
      causes=(ExpectedFailure("configured grants must accumulate from prior authority, never consumed work",
          "crates/iroha_core/src/state/publication/retained_musubi_group/semantic_tests.rs"),)),

    m("HC373", "Original publication: stop source grants after retained semantic completion",
      ["state::publication::retained_musubi_group::semantic::production_tests::real_publication_grants_native_work_after_semantics_complete"],
      causes=(ExpectedFailure("completed semantics must still receive independent native grants for materialization",
          "crates/iroha_core/src/state/publication/retained_musubi_group/production_tests.rs"),)),

    m("HC374", "Original publication: discard canonical nodes while retiring original source readers",
      ["state::publication::retained_musubi_group::semantic::production_tests::real_publication_retires_sources_but_retains_canonical_nodes_after_late_refusal"],
      causes=(ExpectedFailure("canonical nodes must survive original source-reader retirement",
          "crates/iroha_core/src/state/publication/retained_musubi_group/production_tests.rs"),)),

    m("HC375", "Original publication: reread paid source rows while encoding demand remains unmet",
      ["state::publication::retained_musubi_group::semantic::production_tests::real_publication_encoding_wait_does_not_repeat_paid_source_reborrows"],
      causes=(ExpectedFailure("unmet encoding demand must wait without repeating paid original source reborrows",
          "crates/iroha_core/src/state/publication/retained_musubi_group/production_tests.rs"),)),

    m("HC376", "Original publication: reopen retired source descriptors after an outside-reader refusal",
      ["state::publication::retained_musubi_group::semantic::production_tests::real_publication_reader_retirement_refusal_resumes_without_reopening_source"],
      causes=(ExpectedFailure("reader retirement must resume directly after source descriptors retire",
          "crates/iroha_core/src/state/publication/retained_musubi_group/production_tests.rs"),)),

    m("HC385", "State construction: omit original prepaid World pool identity preflight",
      ["state::world_acquisition::pool_identity_tests::fresh_state_refuses_a_foreign_pool_before_resource_admission"],
      causes=(ExpectedFailure("fresh State must reject the original foreign pool before admission",
          "crates/iroha_core/src/state/world_acquisition/pool_identity_tests.rs"),)),

    m("HC386", "SCCP write set: omit the destination pending-generation index",
      ["state::tests::sccp_derived_indexes_bind_inserted_keys_and_deletions_in_merge_write_sets"],
      causes=(ExpectedFailure("every changed SCCP index must appear in its canonical delta",
          "crates/iroha_core/src/state/tests.rs"),)),

    m("HC387", "SCCP write set: omit the reconciliation deadline index",
      ["state::tests::sccp_derived_indexes_bind_inserted_keys_and_deletions_in_merge_write_sets"],
      causes=(ExpectedFailure("every changed SCCP index must appear in its canonical delta",
          "crates/iroha_core/src/state/tests.rs"),)),

    m("HC388", "Snapshot restore: let a direct local policy relax the fixed structural depth",
      ["snapshot::tests::snapshot_scanner_direct_policy_cannot_relax_fixed_structural_depth",
       "snapshot::tests::signed_snapshot_reader_refuses_depth_before_state_decode_with_direct_policy"],
      causes=(ExpectedFailure("direct snapshot policy must not relax the fixed structural depth",
          "crates/iroha_core/src/snapshot/support_policy_tests.rs"),
          ExpectedFailure("signed snapshot depth must refuse before typed State decoding",
          "crates/iroha_core/src/snapshot/support_policy_tests.rs"))),

    m("HC389", "Lane durable tip: reacquire original I/O state before bounded wait",
      ["sumeragi::lanes::store::retirement_probe_tests::durable_tip_zero_wait_does_not_acquire_original_io_state"],
      causes=(ExpectedFailure("a zero-time durable-tip observation must complete while the original I/O state remains held",
          "crates/iroha_core/src/sumeragi/lanes/store/retirement_probe_tests.rs"),)),

    m("HC390", "Retired lane publication: omit original continuation after driver shutdown",
      ["sumeragi::lanes::registry::tests::retired_reconcile_finishes_original_publication_after_create_refusal",
       "sumeragi::lanes::registry::tests::retired_reconcile_finishes_original_publication_after_directory_sync_refusal"],
      causes=(ExpectedFailure("retired reconciliation must finish the original pending publication after refusal clears, then release only its idle in-memory owner",
          "crates/iroha_core/src/sumeragi/lanes/registry/tests.rs"),
          ExpectedFailure("retired reconciliation must finish the original pending publication after refusal clears, then release only its idle in-memory owner",
          "crates/iroha_core/src/sumeragi/lanes/registry/tests.rs"),)),

    m("HC391", "Lane registry Debug: retain original map through formatter callbacks",
      ["sumeragi::lanes::registry::tests::registry_debug_releases_original_map_before_field_callback"],
      causes=(ExpectedFailure("registry Debug field callbacks must not retain the original map lock",
          "crates/iroha_core/src/sumeragi/lanes/registry/tests.rs"),)),

    m("HC392", "Lane runner Debug: retain original map through formatter callbacks",
      ["sumeragi::lanes::registry::tests::runner_debug_releases_original_map_before_field_callback"],
      causes=(ExpectedFailure("runner Debug field callbacks must not retain the original map lock",
          "crates/iroha_core/src/sumeragi/lanes/registry/tests.rs"),)),

    m("HC393", "Lane shutdown: synchronously join original workers in lifecycle polling",
      ["sumeragi::driver::tests::threaded::retirement_tests::retiring_executor_does_not_block_other_lane_transaction_delivery"],
      causes=(ExpectedFailure("retired worker joins must not block the actual lane lifecycle turn",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC394", "Lane shutdown: admit a new incarnation before its same-lane original finishes",
      ["sumeragi::driver::tests::threaded::retirement_tests::retiring_incarnation_blocks_same_lane_start_until_original_workers_finish"],
      causes=(ExpectedFailure("a new incarnation must not acquire startup authority before its same-lane predecessor physically finishes",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC395", "Original joiner publishes before physically joining every original worker",
      ["sumeragi::driver::retirement::tests::original_joiner_physically_joins_workers_before_running_exact_publication"],
      causes=(ExpectedFailure("original publication must wait for every successful physical worker join",
          "crates/iroha_core/src/sumeragi/driver/retirement/tests.rs"),)),

    m("HC422", "Native append bypasses original joining-owner admission",
      ["sumeragi::lanes::store::owner_tests::native_append_without_original_joiner_refuses_before_any_write_or_tip_change"],
      causes=(ExpectedFailure("ownerless append must refuse before any native write, retained write or tip mutation",
          "crates/iroha_core/src/sumeragi/lanes/store/owner_tests.rs"),)),

    m("HC423", "Registry notification performs original native publication on the lifecycle caller",
      ["sumeragi::driver::tests::threaded::retirement_tests::original_orphan_publication_does_not_block_other_lane_transaction_delivery"],
      causes=(ExpectedFailure("original orphan SyncDir must not block another lane's actual lifecycle turn and transaction commit",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC424", "Native store acknowledges a second original joining owner",
      ["sumeragi::lanes::store::owner_tests::native_owner_binding_refuses_repeated_concurrent_and_foreign_admission"],
      causes=(ExpectedFailure("a second original joining owner must fail before replacing or acknowledging a bound store",
          "crates/iroha_core/src/sumeragi/lanes/store/owner_tests.rs"),)),

    m("HC425", "Stopped or failed original publication owner admits another append",
      ["sumeragi::lanes::store::owner_tests::stopped_original_owner_refuses_append_and_stays_bound_until_final_store_release"],
      causes=(ExpectedFailure("a stopped original publication owner must never admit another append",
          "crates/iroha_core/src/sumeragi/lanes/store/owner_tests.rs"),)),

    m("HC426", "Original retirement or final stop ignores admitted append permits",
      ["sumeragi::driver::retirement::tests::retirement_waits_for_every_original_append_permit_before_native_continuation",
       "sumeragi::driver::retirement::tests::final_stop_drains_original_append_permit_without_retrying_publication"],
      causes=(ExpectedFailure("original retirement must wait for every admitted append permit before native continuation",
          "crates/iroha_core/src/sumeragi/driver/retirement/tests.rs"),
          ExpectedFailure("final stop must drain every admitted append permit without retrying publication",
          "crates/iroha_core/src/sumeragi/driver/retirement/tests.rs"))),

    m("HC428", "Proposal tip falsely creates permanent historical opening interest",
      ["sumeragi::lanes::merge::tests::opening_retirement::abandoned_proposal_tip_releases_original_opening_after_certified_retirement"],
      causes=(ExpectedFailure("an abandoned proposal tip must release its original opening after certified retirement",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/opening_retirement.rs"),)),

    m("HC429", "Proposal cancellation leaves original Ready read custody live",
      ["sumeragi::lanes::registry::tests::proposal_reads::cancelled_proposal_releases_actual_ready_read_and_native_lock_without_another_driver_tick"],
      causes=(ExpectedFailure("cancelled proposal reads must release original ready custody without successor traffic",
          "crates/iroha_core/src/sumeragi/lanes/registry/proposal_reads.rs"),)),

    m("HC430", "Historical joining fails to preserve independent original read interest",
      ["sumeragi::lanes::registry::tests::proposal_reads::historical_join_retains_exact_authenticated_body_after_proposal_cancellation"],
      causes=(ExpectedFailure("historical joining must retain the exact original authenticated proposal read",
          "crates/iroha_core/src/sumeragi/lanes/registry/proposal_reads.rs"),)),

    m("HC431", "A live or incompatible successor consumes another original proposal read",
      ["sumeragi::lanes::registry::tests::proposal_reads::successor_proposal_cannot_consume_live_or_incompatible_original_read"],
      causes=(ExpectedFailure("a successor proposal must not consume another live or incompatible original read",
          "crates/iroha_core/src/sumeragi/lanes/registry/proposal_reads.rs"),)),

    m("HC433", "Repeated builds replace the original request before its actual cancellation",
      ["sumeragi::executor::proposal_read_tests::original_lane_read_request_survives_refusal_busy_state_and_incidental_publication"],
      causes=(ExpectedFailure("the original lane read request must survive refusal and incidental publication until explicit cancellation",
          "crates/iroha_core/src/sumeragi/executor/proposal_read_tests.rs"),)),

    m("HC434", "A busy original native operation abandons inherited read cleanup",
      ["sumeragi::lanes::store::refund_tests::busy_original_native_operation_inherits_cancelled_read_cleanup_before_returning"],
      causes=(ExpectedFailure("the original busy native operation must finish cancelled read cleanup before returning",
          "crates/iroha_core/src/sumeragi/lanes/store/refund_tests.rs"),)),

    m("HC435", "Discarded incoming execution retains its original lane read",
      ["sumeragi::executor::proposal_read_tests::discarded_incoming_execution_releases_its_original_lane_read_after_keep_exclusion"],
      causes=(ExpectedFailure("discarded incoming execution must release its own actual lane read without successor traffic", "crates/iroha_core/src/sumeragi/executor/proposal_read_tests.rs"),)),

    m("HC436", "Incoming execution replaces rather than transfers its exact local read request",
      ["sumeragi::executor::proposal_read_tests::authenticated_incoming_execution_moves_the_original_local_lane_request_without_reopening"],
      causes=(ExpectedFailure("authenticated incoming execution must move the exact original local lane request and continue its native source", "crates/iroha_core/src/sumeragi/executor/proposal_read_tests.rs"),)),

    m("HC437", "Read-only parking loses cancellation of the original in-flight frame",
      ["sumeragi::lanes::registry::tests::proposal_reads::cancelled_read_only_incoming_frame_is_released_when_original_inflight_owner_parks"],
      causes=(ExpectedFailure("cancelled incoming read-only custody must retire when the original in-flight owner parks", "crates/iroha_core/src/sumeragi/lanes/registry/proposal_reads.rs"),)),

    m("HC438", "Native cleanup loses cancellation after observing the original flag",
      ["sumeragi::lanes::store::refund_tests::state_read_cancellation_after_cleanup_observation_cannot_be_lost", "sumeragi::lanes::store::refund_tests::batch_read_cancellation_after_cleanup_observation_cannot_be_lost"],
      causes=(ExpectedFailure("cancellation after the original cleanup observation must release that exact read without successor traffic", "crates/iroha_core/src/sumeragi/lanes/store/refund_tests.rs"),
          ExpectedFailure("cancellation after the original cleanup observation must release that exact read without successor traffic", "crates/iroha_core/src/sumeragi/lanes/store/refund_tests.rs"),)),

    m("HC439", "Final active opening caller abandons acknowledged request cancellation",
      ["sumeragi::lanes::registry::tests::isolation_tests::final_inflight_incoming_opening_cleans_cancelled_request_but_keeps_historical_recovery"],
      causes=(ExpectedFailure("the final incoming opening caller must acknowledge cancellation without dropping independent historical recovery", "crates/iroha_core/src/sumeragi/lanes/registry/isolation_tests.rs"),)),

    m("HC443", "Lane sweeps let later registrations consume original cleanup or retirement membership",
      ['sumeragi::lanes::registry::tests::proposal_reads::original_lane_sweep_does_not_wait_for_new_disjoint_opening', 'sumeragi::lanes::registry::tests::proposal_reads::original_sweep_preserves_a_later_same_key_native_owner'],
      causes=(ExpectedFailure('an original lane sweep cannot wait for an unrelated newly registered opening', 'crates/iroha_core/src/sumeragi/lanes/registry/proposal_reads.rs'),
          ExpectedFailure('an original lane sweep cannot retire a later same-key registration', 'crates/iroha_core/src/sumeragi/lanes/registry/proposal_reads.rs'),)),

    m("HC455", "Change capture encodes untouched cell values",
      ["state::authority_registry::complete::original_stream::tests::untouched_cell_delta_keeps_original_identity_without_value_work_or_credit"],
      causes=(ExpectedFailure("untouched cell change capture must admit no value work or credit",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/cell_policy_delta_tests.rs"),)),

    m("HC456", "Change capture constructs unchanged borrowed policy scratch",
      ["state::authority_registry::complete::original_stream::tests::unchanged_policy_delta_skips_projection_scratch_with_exhausted_original_pool"],
      causes=(ExpectedFailure("unchanged policies must skip borrowed projection scratch before allocation",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/cell_policy_delta_tests.rs"),)),

    m("HC457", "Manifest projection ignores original runtime catalog touches",
      ["state::authority_registry::complete::original_stream::tests::runtime_catalog_touch_keeps_manifest_preimage_and_refuses_foreign_binding"],
      causes=(ExpectedFailure("runtime catalog touches must retain original manifest preimage",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/cell_policy_delta_tests.rs"),)),

    m("HC454", "Membership change retry duplicates its retained partial key before original value admission",
      ["state::authority_registry::complete::original_stream::tests::membership_delta_capacity_refusal_keeps_original_key_base_cause_and_refund"],
      causes=(ExpectedFailure("membership retry must retain the exact original partial-key capacity cause",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/membership_delta_tests.rs"),)),

    m("HC450", "Membership publication omits exact rollback advancement",
      ["state::storage_transactions::authority::tests::paired_publication_delta_recreates_exact_advance_replace_repeat_and_empty_cuts"],
      causes=(ExpectedFailure("original rollback delta must recreate exact successor pair",
          "crates/iroha_core/src/state/storage_transactions/authority/delta_tests.rs"),)),

    m("HC451", "Membership delta accepts a substituted original publication surface",
      ["state::storage_transactions::authority::tests::paired_publication_delta_requires_exact_original_surface_before_visitation"],
      causes=(ExpectedFailure("membership delta must reject a substituted original publication surface",
          "crates/iroha_core/src/state/storage_transactions/authority/delta_tests.rs"),)),

    m("HC452", "Original State delta skips committed membership baseline admission",
      ["state::authority_registry::complete::original_stream::tests::membership_delta_base_refusal_precedes_every_change_and_retains_original_retry"],
      causes=(ExpectedFailure("membership base refusal must precede every original change callback",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/membership_delta_tests.rs"),)),

    m("HC453", "Change capture scans and replaces complete membership tables",
      ["state::authority_registry::complete::original_stream::tests::change_membership_capture_uses_only_delta_sets_and_recreates_complete_pair"],
      causes=(ExpectedFailure("membership change capture must avoid complete history scans",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/membership_delta_tests.rs"),)),

    m("HC446", "Change-only original State capture is delivered as a complete snapshot",
      ["state::authority_registry::complete::original_stream::tests::change_intent_matches_complete_stream_but_cannot_emit_a_snapshot"],
      causes=(ExpectedFailure("change-only original capture must refuse complete snapshot delivery before callbacks",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/changes_tests.rs"),)),

    m("HC447", "Change-only original State capture scans untouched native rows",
      ["state::authority_registry::complete::original_stream::tests::change_intent_ignores_untouched_native_rows_and_replays_exact_original_changes"],
      causes=(ExpectedFailure("change capture must inspect only original touched native rows",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/changes_tests.rs"),)),

    m("HC448", "Original change capture replaces its partially encoded key after refusal",
      ["state::authority_registry::complete::original_stream::tests::change_capture_refusal_retains_original_partial_frame_through_retry_and_refund"],
      causes=(ExpectedFailure("change capture retry must retain its original partial key frame",
          "crates/iroha_core/src/state/authority_registry/complete/original_stream/changes_tests.rs"),)),

    m("HC444", "Penalty registration lookup clones a replacement key outside original-pool custody",
      ["sumeragi::penalties::tests::validator_registration_lookup_borrows_original_single_and_multisig_keys_without_allocation"],
      causes=(ExpectedFailure("penalty registration lookup must borrow the exact funded key without replacement allocation",
          "crates/iroha_core/src/sumeragi/penalties/key_custody_tests.rs"),)),

    m("HC449", "Native socket qualification disables selected original row withholding",
      ["sumeragi::node::tests::dataspace_roots::selective_rs16_tests::native_socket_selective_signed_rows_preserve_partial_delivery_and_original_paid_recovery"],
      causes=(ExpectedFailure("selected original row deprivation must prevent native Apply",
          "crates/iroha_core/src/sumeragi/node/tests/selective_rs16_tests.rs"),)),

    m("HC432", "Lane startup erases the original decode refusal into a bare WouldBlock",
      ["sumeragi::lanes::executor::native_decode_tests::startup_refusal_observation_borrows_the_original_native_recovery_carrier"],
      causes=(ExpectedFailure("lane startup must retain its original decode refusal through the public startup projection",
          "crates/iroha_core/src/sumeragi/lanes/executor/native_decode_tests.rs"),)),

    m("HC427", "Secondary worker panic payload is destroyed before all original physical joins",
      ["sumeragi::driver::retirement::tests::original_worker_panics_keep_secondary_payloads_until_every_physical_join_finishes"],
      causes=(ExpectedFailure("secondary panic payloads must remain owned until every original worker physically joins",
          "crates/iroha_core/src/sumeragi/driver/retirement/tests.rs"),)),

    m("HC419", "Startup retirement drops its original admitted publication job",
      ["sumeragi::driver::tests::threaded::retirement_tests::retired_startup_keeps_publication_on_its_original_joiner"],
      causes=(ExpectedFailure("committed startup retirement must finish publication on its original joiner without blocking another lane",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC420", "Final startup shutdown omits the original publication stop signal",
      ["sumeragi::driver::tests::threaded::retirement_tests::final_startup_shutdown_preserves_unpublished_original_store"],
      causes=(ExpectedFailure("final startup shutdown must stop its admitted job and preserve the original unpublished store",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC421", "Original worker panic is discarded before retirement publication",
      ["sumeragi::driver::retirement::tests::original_worker_panic_never_authorizes_publication_or_retirement_success"],
      causes=(ExpectedFailure("a failed original worker join must retain failure and never authorize publication",
          "crates/iroha_core/src/sumeragi/driver/retirement/tests.rs"),)),



    m("HC440", "Read-only lane source: accept a copy of the locked first frame",
      ["sumeragi::lanes::store::tests::read_only_first_frame_requires_the_locked_file_even_for_identical_bytes"],
      causes=(ExpectedFailure("frame one must be the file held by the original history lock",
          "crates/iroha_core/src/sumeragi/lanes/store/tests.rs"),)),

    m("HC418", "Read-only lane source: discard a funded original on post-open NotFound",
      ["sumeragi::lanes::registry::tests::read_only_destruction_tests::read_only_post_open_not_found_retains_original_source"],
      causes=(ExpectedFailure("post-open NotFound must retain the original funded frame and authority without recapture",
          "crates/iroha_core/src/sumeragi/lanes/registry/read_only_destruction_tests.rs"),)),

    m("HC416", "Lane startup: observe transfer and cancellation in separate phase-lock decisions",
      ["sumeragi::driver::startup::tests::cancelled_ready_transfer_keeps_original_joiner_until_every_worker_finishes"],
      causes=(ExpectedFailure("cancelled Ready transfer must retain its original physical joining owner",
          "crates/iroha_core/src/sumeragi/driver/startup/tests.rs"),)),

    m("HC404", "Lane startup: synchronously wait on original preparation in lifecycle admission",
      ["sumeragi::driver::tests::threaded::retirement_tests::native_lane_startup_sync_does_not_block_other_lane_transaction_delivery"],
      causes=(ExpectedFailure("original native startup SyncFile must not block another lane's actual lifecycle turn and transaction commit",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC405", "Lane startup: omit original Ready transfer transaction wake",
      ["sumeragi::driver::tests::threaded::retirement_tests::ready_transfer_reissues_consumed_transaction_wake_to_original_workers"],
      causes=(ExpectedFailure("Ready transfer must redeliver the consumed transaction wake to the original workers",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC406", "Lane startup: expose Ready after the original joining thread already ended",
      ["sumeragi::driver::startup::tests::pending_ready_with_finished_original_joiner_stays_owned_and_unexposed"],
      causes=(ExpectedFailure("Ready must remain unexposed with exact workers when its original joiner already ended",
          "crates/iroha_core/src/sumeragi/driver/startup/tests.rs"),)),

    m("HC407", "Lane startup: refund original startup registration before receiving worker joins",
      ["sumeragi::driver::startup::tests::pending_transfer_retains_original_startup_charge_until_worker_join"],
      causes=(ExpectedFailure("original startup registration and control charge must survive transfer until workers join",
          "crates/iroha_core/src/sumeragi/driver/startup/tests.rs"),)),

    m("HC408", "Lane startup: terminalize actual native I/O instead of retrying its original stage",
      ["sumeragi::lanes::runner::startup::tests::original_record_log_os_failure_retries_same_stage_and_store"],
      causes=(ExpectedFailure("original custody log I/O must retry without replacing the startup generation",
          "crates/iroha_core/src/sumeragi/lanes/runner/startup/tests.rs"),)),

    m("HC409", "Lane startup: treat changed native directory custody as retryable physical I/O",
      ["sumeragi::lanes::runner::startup::tests::changed_original_directory_custody_is_terminal_without_native_retry"],
      causes=(ExpectedFailure("actual changed directory custody must remain a typed terminal refusal",
          "crates/iroha_core/src/sumeragi/lanes/runner/startup/tests.rs"),)),

    m("HC410", "Lane startup: retain a retired failed generation after successful physical cleanup",
      ["sumeragi::driver::tests::threaded::retirement_tests::stale_failed_startup_releases_same_lane_only_after_original_workers_join"],
      causes=(ExpectedFailure("committed retirement must release the original failed startup after successful physical cleanup",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC411", "Lane startup: discard original completed native refusal source in a diagnostic string",
      ["sumeragi::lanes::runner::startup::tests::custom_custody_other_stays_terminal_with_its_original_source"],
      causes=(ExpectedFailure("terminal native source must remain typed",
          "crates/iroha_core/src/sumeragi/lanes/runner/startup/tests.rs"),)),

    m("HC412", "Lane installation: classify deterministic record encoding failure as generic Other",
      ["sumeragi::driver::persist::tests::installation_encoding_refusal_preserves_original_record_error"],
      causes=(ExpectedFailure("installation encoding refusal must stay deterministic InvalidData",
          "crates/iroha_core/src/sumeragi/driver/persist.rs"),)),

    m("HC413", "Lane startup: certify retirement from a missing or failed original joiner",
      ["sumeragi::driver::startup::tests::cancelled_failed_joiner_cannot_report_startup_retirement_success"],
      causes=(ExpectedFailure("failed or missing original joiner must never certify retired startup success",
          "crates/iroha_core/src/sumeragi/driver/startup/tests.rs"),)),

    m("HC860", "Lane retirement: ignore retained evidence custody",
      ["sumeragi::lanes::store::retirement::tests::retirement_keeps_custody_and_interior_merge_dependencies_after_they_leave_the_tip"],
      causes=(ExpectedFailure("the undo generation still needs original evidence ancestry",
          "crates/iroha_core/src/sumeragi/lanes/store/retirement/tests.rs"),)),

    m("HC861", "Lane retirement: ignore an interior global merge",
      ["sumeragi::lanes::store::retirement::tests::retirement_keeps_custody_and_interior_merge_dependencies_after_they_leave_the_tip"],
      causes=(ExpectedFailure("a retained interior merge still requires its exact lane frames",
          "crates/iroha_core/src/sumeragi/lanes/store/retirement/tests.rs"),)),

    m("HC862", "Lane retirement: skip independent reader exclusion",
      ["sumeragi::lanes::store::retirement::tests::interrupted_frame_reclamation_waits_for_readers_and_rejects_misplaced_frames"],
      causes=(ExpectedFailure("an independent inspection must retain every original frame",
          "crates/iroha_core/src/sumeragi/lanes/store/retirement/tests.rs"),)),

    m("HC1101", "Archived lane: join a lane block of another branch to the lane cut tip",
      ["sumeragi::lanes::original::tests::a_cut_tip_joins_its_own_block_and_its_direct_child_only"],
      causes=(ExpectedFailure("a lane block of another branch must not join the lane cut tip",
          "crates/iroha_core/src/sumeragi/lanes/original/tests.rs"),)),

    m("HC1102", "Archived lane: merge the transactions of an original lane block",
      ["sumeragi::lanes::original::tests::only_the_height_selects_an_encoding"],
      causes=(ExpectedFailure("only a current lane block is a merge input",
          "crates/iroha_core/src/sumeragi/lanes/original/tests.rs"),)),

    m("HC1103", "Archived lane: use transaction hashes that do not reproduce the certified result",
      ["sumeragi::lanes::original::tests::an_original_payload_yields_only_what_its_certified_result_binds"],
      causes=(ExpectedFailure("an original payload must reproduce its certified result",
          "crates/iroha_core/src/sumeragi/lanes/original/tests.rs"),)),

    m("HC1104", "Archived lane: open a store that ends below the lane cut tip",
      ["sumeragi::lanes::store::original_tests::a_short_or_missing_archive_refuses_and_never_becomes_a_new_lane"],
      causes=(ExpectedFailure("a store without its whole archive must refuse to open",
          "crates/iroha_core/src/sumeragi/lanes/store/original_tests.rs"),)),

    m("HC1105", "Archived lane: reclaim the archived frames of a retired lane",
      ["sumeragi::lanes::store::retirement::tests::archived_lane_frames_survive_every_retirement"],
      causes=(ExpectedFailure("a retired lane must keep its archived frames",
          "crates/iroha_core/src/sumeragi/lanes/store/retirement/tests.rs"),)),

    m("HC1106", "Archived lane: ignore a certified result that differs from the successor's parent",
      ["sumeragi::lanes::store::original_tests::every_archived_block_must_be_the_parent_its_successor_names"],
      causes=(ExpectedFailure("an archived block with another certified result must not start its lane",
          "crates/iroha_core/src/sumeragi/lanes/store/original_tests.rs"),)),

    # One hook in the admission of a decoded batch, one in the live check against committed State.
    # Each control reaches only its own hook, so both hooks are observed.
    m("HC1107", "Archived lane: admit a lane block anchored in the original encoding",
      ["sumeragi::lanes::executor::original_tests::a_validator_refuses_a_lane_block_anchored_at_the_last_archived_block",
       "sumeragi::lanes::executor::original_tests::a_running_seat_takes_no_archived_global_block_as_a_lane_anchor"],
      causes=tuple(ExpectedFailure(cause, "crates/iroha_core/src/sumeragi/lanes/executor/original_tests.rs")
          for cause in ("a lane block anchored in the archive must be refused as archived",
                        "an applied archived block must not be a lane anchor"))),

    m("HC1108", "Archived lane: propose before the first current Global block is applied",
      ["sumeragi::lanes::executor::original_tests::four_seats_with_waiting_work_come_through_the_first_current_global_block"],
      causes=(ExpectedFailure("a seat at the last archived block must wait for its first anchor",
          "crates/iroha_core/src/sumeragi/lanes/executor/original_tests.rs"),)),

    m("HC875", "Lane retirement: accept a nonempty State without this startup's authenticated snapshot",
      ["sumeragi::node::replay::check::tests::authenticated_restart_replays_the_original_suffix_after_reclaiming_merged_lane_history"],
      causes=(ExpectedFailure("a nonempty State alone cannot release retired history",
          "crates/iroha_core/src/sumeragi/node/replay/check/tests.rs"),)),

    m("HC898", "Startup: persist a history boundary from an unauthenticated World",
      ["sumeragi::node::replay::check::boundary_tests::publication_ignores_an_injected_world_only_boundary"],
      causes=(ExpectedFailure("unauthenticated World data must not advance the durable boundary at startup",
          "crates/iroha_core/src/sumeragi/node/replay/check/boundary_tests.rs"),)),

    m("HC899", "Replay: classify an in-memory prefix as an authenticated snapshot",
      ["sumeragi::node::replay::check::tests::absent_body_is_missing_history_above_the_reproduced_prefix"],
      causes=(ExpectedFailure("a cold replay prefix must never qualify as a snapshot",
          "crates/iroha_core/src/sumeragi/node/replay/check/tests.rs"),)),

    m("HC403", "Read-only lane source: retain initial absence as a corrupt committed restore job",
      ["sumeragi::lanes::store::tests::read_only_missing_frame_preserves_not_found_and_reopens_after_publication"],
      causes=(ExpectedFailure("read-only absent frame must remain NotFound before any retained restore job",
          "crates/iroha_core/src/sumeragi/lanes/store/tests.rs"),)),

    m("HC402", "Read-only lane frames: destroy final original historical authority beneath the read mutex",
      ['sumeragi::lanes::registry::tests::read_only_destruction_tests::completed_read_only_frame_destroys_final_authority_after_read_unlock', 'sumeragi::lanes::registry::tests::read_only_destruction_tests::missing_read_only_frame_destroys_final_authority_after_read_unlock', 'sumeragi::lanes::registry::tests::read_only_destruction_tests::reselected_read_only_frame_destroys_each_final_authority_after_read_unlock'],
      causes=tuple(ExpectedFailure('final original read-only authority destructor must run after read mutex unlock', 'crates/iroha_core/src/sumeragi/lanes/registry/read_only_destruction_tests.rs') for _ in range(3))),

    m("HC415", "Lane registry retirement: destroy the final original authority beneath the registry map guard",
      ['sumeragi::lanes::registry::tests::destruction_tests::explicit_ready_retirement_destroys_original_authority_after_registry_unlock', 'sumeragi::lanes::registry::tests::destruction_tests::applied_ready_retirement_destroys_original_authority_after_registry_unlock', 'sumeragi::lanes::registry::tests::destruction_tests::explicit_opening_retirement_destroys_original_authority_after_registry_unlock', 'sumeragi::lanes::registry::tests::destruction_tests::applied_opening_retirement_destroys_original_authority_after_registry_unlock'],
      causes=tuple(ExpectedFailure("final original lane authority destructor must run after registry unlock",
          'crates/iroha_core/src/sumeragi/lanes/registry/destruction_tests.rs') for _ in range(4))),

    m("HC414", "Native driver omits its required original publication admission",
      ["sumeragi::driver::tests::threaded::retirement_tests::native_driver_binds_original_publication_before_its_first_append"],
      causes=(ExpectedFailure("native driver readiness must bind its exact funded joining owner before the first append",
          "crates/iroha_core/src/sumeragi/driver/tests/threaded_retirement.rs"),)),

    m("HC365", "Retail idle maintenance: omit original native receipt-purpose admission",
      ['retail_fee_tests::original_idle_sweep_admits_exact_native_receipts_before_carrier_execution', 'retail_fee_tests::original_idle_sweep_keeps_bounded_month_prefix_and_fair_native_share', 'retail_fee_tests::original_one_entry_native_policy_alternates_retail_and_sns_admission'],
      causes=(
          ExpectedFailure('original idle sweep must admit its own receipt purpose', "crates/iroha_core/src/retail_fee_tests.rs"),
          ExpectedFailure('original native pool must admit a fair exact retail prefix', "crates/iroha_core/src/retail_fee_tests.rs"),
          ExpectedFailure('one finite native slot alternates by height', "crates/iroha_core/src/retail_fee_tests.rs"),
      )),

    m("HC364", "Lane recovery: hold the shared registry through original native recovery",
      ['sumeragi::lanes::registry::tests::isolation_tests::original_lane_recovery_allows_ready_disjoint_owner_during_native_sync', 'sumeragi::lanes::registry::tests::isolation_tests::original_lane_recovery_retains_in_flight_historical_join_through_retirement', 'sumeragi::lanes::registry::tests::isolation_tests::original_lane_recovery_runtime_refusal_cancels_only_after_active_owner_returns'],
      causes=tuple(ExpectedFailure("original lane recovery must release the shared registry before native I/O",
          "crates/iroha_core/src/sumeragi/lanes/registry/isolation_tests.rs") for _ in range(3))),

    m("HC354", "Geometry recovery: notify original physical waiters under sibling fences",
      ['kura::lane_geometry::tests::original_recovery_release_tests::original_geometry_preflight_success_notifies_after_all_fences', 'kura::lane_geometry::tests::original_recovery_release_tests::original_geometry_preflight_refusal_notifies_after_all_fences', 'kura::lane_geometry::tests::original_recovery_release_tests::original_geometry_replay_success_notifies_after_all_fences', 'kura::lane_geometry::tests::original_recovery_release_tests::original_geometry_replay_refusal_notifies_after_all_fences', 'kura::lane_geometry::tests::original_recovery_release_tests::original_geometry_startup_success_notifies_after_all_fences', 'kura::lane_geometry::tests::original_recovery_release_tests::original_geometry_startup_refusal_notifies_after_all_fences', 'kura::lane_geometry::tests::original_recovery_release_tests::original_geometry_recovery_partial_refusals_keep_exact_errors_and_release_sources', 'kura::lane_geometry::tests::original_recovery_release_tests::original_geometry_recovery_unwind_notifies_after_every_acquired_fence'],
      causes=tuple(ExpectedFailure("original geometry recovery notice must wait for every physical fence",
          "crates/iroha_core/src/kura/lane_geometry_tests/09_recovery_releases.rs")
          for _ in range(8))),

    m("HC353", "Native lane authority: notify original State readers under scan and registry locks",
      ['sumeragi::lanes::registry::tests::original_native_history_reader_success_reenters_after_scan_unlock', 'sumeragi::lanes::registry::tests::original_native_history_reader_absence_reenters_after_scan_unlock', 'sumeragi::lanes::registry::tests::original_native_history_reader_error_reenters_after_scan_unlock', 'sumeragi::lanes::registry::tests::original_native_history_reader_reentry_preserves_concurrent_ready_owner', 'sumeragi::lanes::registry::tests::original_native_history_partial_reader_refusal_retains_exact_source_after_unlock', 'sumeragi::lanes::registry::tests::original_authority_recheck_retains_reentrant_opening_and_historical_interest'],
      causes=tuple(ExpectedFailure("original State reader notices must follow scan and registry unlock",
          "crates/iroha_core/src/sumeragi/lanes/registry/tests.rs")
          for _ in range(6))),

    m("HC351", "Native lane history: refund original authenticated scan owners under the scan mutex",
      ['sumeragi::runtime_availability::refund_tests::original_history_scan_progress_refunds_after_scan_unlock', 'sumeragi::runtime_availability::refund_tests::original_history_scan_finish_refunds_after_scan_unlock', 'sumeragi::runtime_availability::refund_tests::original_history_scan_cancellation_refunds_after_scan_unlock', 'sumeragi::runtime_availability::refund_tests::original_history_scan_stale_cut_refunds_after_scan_unlock', 'sumeragi::runtime_availability::refund_tests::original_history_scan_terminal_cleanup_refunds_after_scan_unlock', 'sumeragi::runtime_availability::refund_tests::original_history_scan_cancelled_error_refunds_after_scan_unlock', 'sumeragi::runtime_availability::refund_tests::original_history_scan_invalid_prefix_refunds_after_scan_unlock', 'sumeragi::runtime_availability::refund_tests::original_history_scan_refused_retry_refunds_after_scan_unlock'],
      causes=tuple(ExpectedFailure("original history refund must wait for scan unlock",
          "crates/iroha_core/src/sumeragi/runtime_availability/refund_tests.rs")
          for _ in range(8))),

    m("HC350", "Lane store completion: release original charged owners under state or enclosing batch guards",
      ['sumeragi::lanes::store::refund_tests::original_lane_body_refund_waits_for_state_unlock',
       'sumeragi::lanes::store::refund_tests::original_lane_batch_refund_waits_for_both_original_guards',
       'sumeragi::lanes::store::refund_tests::original_lane_entry_refund_waits_for_state_unlock',
       'sumeragi::lanes::store::refund_tests::original_lane_authenticated_height_refund_waits_for_state_unlock',
       'sumeragi::lanes::store::refund_tests::original_lane_append_refund_waits_for_state_unlock',
       'sumeragi::lanes::store::refund_tests::original_lane_repeated_append_refund_waits_for_state_unlock',
       'sumeragi::lanes::store::refund_tests::original_lane_rejected_append_refund_waits_for_state_unlock',
       'sumeragi::lanes::store::refund_tests::original_lane_opening_refund_follows_complete_recovery_cleanup'],
      causes=tuple(ExpectedFailure(cause, "crates/iroha_core/src/sumeragi/lanes/store/refund_tests.rs")
          for cause in [
              *(["original lane operation refund must wait for both state and batch unlock"] * 7),
              "original lane opening refund must wait for completed recovery cleanup",
          ])),

    m("HC349", "Lane reconciliation: retain the running topology lock through original store retirement",
      ["sumeragi::lanes::registry::tests::original_runtime_retirement_refunds_after_registry_and_runner_unlock"],
      causes=(ExpectedFailure("original lane retirement refund must wait for both registry and runner unlock",
          "crates/iroha_core/src/sumeragi/lanes/registry/tests.rs"),)),

    m("HC347", "Ingress route retirement: refund the original sink under the route writer",
      ["sumeragi::net::tests::ingress_unregister_refunds_outside_original_route_lock"],
      causes=(ExpectedFailure("original ingress refund must run after the route lock releases",
          "crates/iroha_core/src/sumeragi/net.rs"),)),

    m("HC890", "Shared ingress: always poll a busy lane's controls before disjoint manifests and rows",
      ["sumeragi::net::tests::saturated_instance_cannot_starve_disjoint_manifests_and_rows"],
      causes=(ExpectedFailure("a refused control backlog must preserve disjoint FIFO service and exact routing",
          "crates/iroha_core/src/sumeragi/net.rs"),)),

    m("HC1113", "Skip the per-instance proposal service turn under continuous control traffic",
      ["sumeragi::driver::ingress::tests::control_flood_preserves_proposal_and_bulk_turns"],
      causes=(ExpectedFailure("a continuous control backlog must allow the waiting proposal its turn",
          "crates/iroha_core/src/sumeragi/driver/ingress.rs"),)),

    m("HC1124", "global availability: resume from a kept identity without reaching its tip from the present one",
      ["sumeragi::runtime_availability::parent_ladder::tests::a_later_tip_uses_a_ladder_only_if_its_ancestry_reaches_the_owner"],
      causes=(ExpectedFailure("a walk must not resume from an identity outside the ancestry of its own tip",
          "crates/iroha_core/src/sumeragi/runtime_availability/parent_ladder.rs"),)),
    m("HC1123", "global availability: restart every ascending parent read at the captured tip",
      ["sumeragi::runtime_availability::tests::ascending_global_authority_does_not_restart_at_the_tip"],
      causes=(ExpectedFailure("a peer that asks for the chain in order must not cost a walk from the tip for each block",
          "crates/iroha_core/src/sumeragi/runtime_availability/tests.rs"),)),

    m("HC896", "Queue gossip: retain a retired admission in the send FIFO",
      ["queue::pending_order::tests::gossip_fifo_retains_one_position_per_live_admission"],
      causes=(ExpectedFailure("retirement must release the original gossip position before the next poll",
          "crates/iroha_core/src/queue/pending_order.rs"),)),

    m("HC997", "Queue gossip: use the next resend in place of a retired position",
      ["queue::pending_order::tests::gossip_retry_cannot_replace_another_position_in_the_same_poll"],
      causes=(ExpectedFailure("a resend cannot occupy another admission's retired position",
          "crates/iroha_core/src/queue/pending_order.rs"),)),

    m("HC1016", "Gossip dispatch: reuse an earlier State publication at the next target",
      ["gossiper::tests::gossip_dispatch_rechecks_original_publication_before_each_target"],
      causes=(ExpectedFailure("an earlier publication cannot authorize a later gossip target",
          "crates/iroha_core/src/gossiper.rs"),)),

    m("HC1017", "Gossip dispatch: accept the same hash under a new Queue admission",
      ["gossiper::tests::gossip_dispatch_and_delayed_retry_cannot_adopt_same_hash_readmission"],
      causes=(ExpectedFailure("a prepared gossip frame cannot borrow a replacement admission",
          "crates/iroha_core/src/gossiper.rs"),)),

    m("HC1023", "Queue gossip: schedule a new admission behind due resends",
      ["gossiper::tests::queue_admission_joins_the_fresh_gossip_list"],
      causes=(ExpectedFailure("a new admission waits for its first forward in the fresh list",
          "crates/iroha_core/src/gossiper/fresh_forward_tests.rs"),)),

    m("HC1024", "Fresh gossip: hold a forwarded admission in the slot the next tick releases",
      ["gossiper::tests::forwarded_admission_waits_a_full_resend_horizon"],
      causes=(ExpectedFailure("a forwarded admission waits a full resend horizon before its first resend",
          "crates/iroha_core/src/gossiper/fresh_forward_tests.rs"),)),

    m("HC1025", "Queue admission: leave fresh admissions for the next gossip tick",
      ["gossiper::tests::queue_admission_wakes_the_gossiper"],
      causes=(ExpectedFailure("an admission must wake the gossiper",
          "crates/iroha_core/src/gossiper/fresh_forward_tests.rs"),)),

    m("HC1026", "Fresh gossip: forward fresh admissions through relay back-pressure",
      ["gossiper::tests::forward_pass_holds_fresh_admissions_under_relay_backpressure"],
      causes=(ExpectedFailure("relay back-pressure holds fresh admissions for the periodic tick",
          "crates/iroha_core/src/gossiper/fresh_forward_tests.rs"),)),

    m("HC1027", "Fresh gossip: let every admission postpone an armed forward deadline",
      ["gossiper::worker::tests::a_stream_of_admissions_cannot_postpone_an_armed_forward"],
      causes=(ExpectedFailure("a stream of admissions cannot postpone an armed forward",
          "crates/iroha_core/src/gossiper/worker/tests.rs"),)),

    m("HC1028", "Fresh gossip: offer due resends in a forward pass between ticks",
      ["gossiper::tests::forward_pass_leaves_due_resends_to_the_tick"],
      causes=(ExpectedFailure("a forward pass leaves due resends to the periodic tick",
          "crates/iroha_core/src/gossiper/fresh_forward_tests.rs"),)),

    m("HC1042", "Periodic gossip: give fresh admissions every tick ahead of due resends",
      ["gossiper::tests::full_fresh_batches_cannot_starve_due_resends"],
      causes=(ExpectedFailure("a due resend must advance despite continuous fresh admissions",
          "crates/iroha_core/src/gossiper/fresh_forward_tests.rs"),)),

    m("HC1043", "Gossip worker: let consecutive full forwards skip waiting messages",
      ["gossiper::worker::tests::full_forward_batches_and_queued_messages_both_advance"],
      causes=(ExpectedFailure("skipped a waiting message",
          "crates/iroha_core/src/gossiper/worker/tests.rs"),)),

    m("HC1044", "Gossip worker: let consecutive messages skip a ready forward",
      ["gossiper::worker::tests::full_forward_batches_and_queued_messages_both_advance"],
      causes=(ExpectedFailure("skipped a ready forward",
          "crates/iroha_core/src/gossiper/worker/tests.rs"),)),

    m("HC843", "Restricted gossip: accept a valid prefix of a frame spanning multiple routes",
      ["gossiper::tests::gossip_accepts_restricted_route_match"],
      causes=(ExpectedFailure("restricted batches must reject a foreign or incomplete route before admitting any prefix",
          "crates/iroha_core/src/gossiper_restricted_route_tests.rs"),)),

    m("HC844", "Shared relay: renew every route's cooldown on every observed drop",
      ["gossiper::tests::sustained_relay_drops_cannot_extend_another_routes_gossip_cooldown"],
      causes=(ExpectedFailure("shared relay drops must permit a gossip turn after each configured cooldown",
          "crates/iroha_core/src/gossiper.rs"),)),

    m("HC874", "Restricted gossip: discard the retained frame on local root authority read refusal",
      ["gossiper::worker::tests::restricted_gossip_preserves_original_on_authority_refusal_and_rechecks_membership"],
      causes=(ExpectedFailure("restricted root read refusal must retain the inbound owner",
          "crates/iroha_core/src/gossiper/worker/tests.rs"),)),

    m("HC346", "Native Queue sampling: acquire SCCP history before an eligible candidate needs it",
      ["queue::tests::native_sampling_only_requires_original_time_for_live_sccp_candidates"],
      causes=(ExpectedFailure("ordinary native sampling has no SCCP committed-history dependency",
          "crates/iroha_core/src/queue/pressure_resync_tests.rs"),)),

    m("HC344", "Native lane merge: replace an authenticated sealed reveal with its inner external transaction",
      ["sumeragi::lanes::merge::tests::sealed_entrypoints::certified_merge_retains_sealed_carrier_and_enforces_original_salt_before_execution"],
      causes=(ExpectedFailure("certified lane merge retains the complete original entrypoint",
          "crates/iroha_core/src/sumeragi/lanes/merge_tests/sealed_entrypoints.rs"),)),

    m("HC270", "AMX discovery: require an AMX coordinates file for authenticated zero-record history",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::discovery::native_amx_discovery_advances_ordinary_global_height_then_delivers_both_final_tip_decisions"],
      causes=(ExpectedFailure("authenticated zero-record height must advance without an AMX coordinates file",
          "crates/iroha_core/src/sumeragi/amx/native/tests/paid_borrowed_custody/discovery.rs"),)),

    m("HC330", "AMX handoff discovery: omit authenticated final epoch boundaries without AMX records",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::handoffs::native_amx_handoff_discovery_delivers_final_boundary_without_record_and_replays_both_roots"],
      causes=(ExpectedFailure("authenticated final epoch boundary must deliver its handoff without an AMX row or successor",
          "crates/iroha_core/src/sumeragi/amx/native/tests/paid_borrowed_custody/handoffs.rs"),)),

    m("HC879", "AMX approval scope: accept a non-owner under an installed executor",
      ["executor::root_scope::tests::amx_approvals::permissive_executor_and_native_dispatch_cannot_issue_or_revoke_another_owners_amx_consent"],
      causes=(ExpectedFailure("a permissive executor cannot stand in for the debit owner: Ok(())",
          "crates/iroha_core/src/executor/root_scope/tests/amx_approvals.rs"),)),
    m("HC341", "AMX approval scope: omit the exact direct private-root consent classifier",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::authorization::native_amx_exact_owner_grant_revocation_and_separate_relay_preserve_settlement",
       "sumeragi::amx::native::tests::paid_borrowed_custody::approval_proof::native_amx_approval_proof_requires_owner_grant_and_rechecks_exact_private_cut"],
      causes=(
          ExpectedFailure("actual debit owner grants the exact native AMX intent",
              "crates/iroha_core/src/sumeragi/amx/native/tests.rs"),
          ExpectedFailure("actual debit owner grants the exact native AMX intent",
              "crates/iroha_core/src/sumeragi/amx/native/tests.rs"),)),

    m("HC342", "AMX discovery: acquire another destination's target graph before route selection",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::route_discovery::native_amx_route_discovery_retains_refused_handoff_while_another_destination_advances"],
      causes=(ExpectedFailure("requested route must be selected before unrelated target graph acquisition",
          "crates/iroha_core/src/sumeragi/amx/native/tests/paid_borrowed_custody/route_discovery.rs"),)),

    m("HC338", "AMX expiry recovery: accept a Decision source from the wrong root",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::expiry_recovery::native_amx_expiry_recovery_authenticates_final_decision_after_restart_and_rechecks_cached_positive"],
      causes=(ExpectedFailure("a child root cannot authenticate the Global expiry decision",
          "crates/iroha_core/src/sumeragi/amx/native/tests/paid_borrowed_custody/expiry_recovery.rs"),)),

    m("HC339", "AMX expiry recovery: promote a cached positive height without a fresh authenticated read",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::expiry_recovery::native_amx_expiry_recovery_authenticates_final_decision_after_restart_and_rechecks_cached_positive"],
      causes=(ExpectedFailure("cached positive height must reauthenticate original proof before suppressing a carrier",
          "crates/iroha_core/src/sumeragi/amx/native/tests/paid_borrowed_custody/expiry_recovery.rs"),)),

    m("HC333", "Routing lane first Prepare: accept a substituted execution source",
      ["sumeragi::lanes::executor::native_decode_tests::native_lane_first_prepare_admission_binds_original_source_and_retains_its_charge"],
      causes=(ExpectedFailure("certification never exempts source substitution",
          "crates/iroha_core/src/sumeragi/lanes/executor/native_decode_tests.rs"),)),

    m("HC328", "Fresh proposer: omit captured time while retaining original signed inputs",
      ["sumeragi::executor::payload_owner::tests::fresh_view_refreshes_authenticated_block_time_without_replacing_signed_input"],
      causes=(ExpectedFailure("fresh view must refresh certified time without another signed transaction",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),

    m("HC329", "Native execution: reject authenticated proposer time above the required floor",
      ["sumeragi::executor::clock_tests::authenticated_proposer_time_above_floor_executes_and_replays_without_restamping"],
      causes=(ExpectedFailure("authenticated proposer time above the input floor must execute: Ok(Some(Invalid))",
          "crates/iroha_core/src/sumeragi/executor/clock_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),

    m("HC327", "Routing lane: lend retained payload after its original Queue admission retires",
      ["sumeragi::lanes::executor::queue_lease_tests::lane_original_queue_lease_retires_expiry_and_withdrawal_during_clock_wait",
       "sumeragi::lanes::executor::queue_lease_tests::lane_original_queue_lease_rechecks_withdrawal_after_actual_encoding",
       "sumeragi::lanes::executor::queue_lease_tests::lane_original_queue_lease_preserves_same_output_across_clock_rewind_and_retires_readmission"],
      causes=(ExpectedFailure("lane clock retry must retire expired or withdrawn original Queue admission",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),
          ExpectedFailure("lane retained output must not outlive its original Queue admission",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),
          ExpectedFailure("same-hash readmission must not revive the retained lane Queue lease",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"))),

    m("HC283", "SCCP native registration: omit the retained forgery generation floor",
      ["smartcontracts::isi::sccp::governance::registration::tests::native_forgery_publication_requires_a_strictly_newer_pin"],
      causes=(ExpectedFailure("SCCP registration must exclude the retained forged generation",
          "crates/iroha_core/src/smartcontracts/isi/sccp/governance/registration/tests.rs"),)),

    m("HC284", "SCCP route proposal: bypass the Parliament ballot gate with proposer permission",
      ["smartcontracts::isi::world::isi::tests::sccp_route_governance_proposal_requires_permission_or_bond"],
      causes=(ExpectedFailure("SCCP proposer permission must not bypass the Parliament ballot gate",
          "crates/iroha_core/src/smartcontracts/isi/world_sccp_governance_tests.rs"),)),

    m("HC285", "SCCP deployment attestation: lower a retained forgery floor",
      ["smartcontracts::isi::sccp::governance::holds::tests::native_offence_release_and_later_attestation_never_lower_the_floor"],
      causes=(ExpectedFailure("SCCP attestation must never lower the retained forgery floor",
          "crates/iroha_core/src/smartcontracts/isi/sccp/governance/holds/tests.rs"),)),

    m("HC286", "SCCP quarantine: replace the original permanent cause",
      ["smartcontracts::isi::sccp::governance::holds::tests::quarantine_retains_its_original_cause_across_replays_and_progress"],
      causes=(ExpectedFailure("SCCP quarantine must preserve its original permanent cause",
          "crates/iroha_core/src/smartcontracts/isi/sccp/governance/holds/tests.rs"),)),

    m("HC287", "SCCP forged mint: omit authenticated finalization payload binding",
      ["smartcontracts::isi::sccp::reconciliation::tests::forged_mint_requires_exact_registered_event_and_payload_binding"],
      causes=(ExpectedFailure("a different payload id must not count forged supply",
          "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation/tests.rs"),)),

    m("HC288", "SCCP retirement: retire a quarantined revision before reconciliation",
      ["smartcontracts::isi::sccp::governance::holds::tests::quarantined_retirement_requires_the_single_completed_reconciliation_window"],
      causes=(ExpectedFailure("SCCP quarantined retirement must await reconciliation",
          "crates/iroha_core/src/smartcontracts/isi/sccp/governance/holds/tests.rs"),)),

    m("HC295", "SCCP panel seats: replace originals before the acceptance deadline",
      ["smartcontracts::isi::sccp::fast_pause::tests::sccp_pause_seats_replace_only_unaccepted_in_primary_then_backup_order_at_deadline"],
      causes=(ExpectedFailure("reserve replacement must wait until the exact acceptance deadline",
          "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause/tests.rs"),)),

    m("HC296", "SCCP pause certification: count revoked endorsers toward quorum",
      ["smartcontracts::isi::sccp::fast_pause::certification::tests::sccp_pause_certification_rechecks_revoked_members_and_exact_close_after_halt"],
      causes=(ExpectedFailure("revoked endorsers must not count toward certification quorum",
          "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause/certification/tests.rs"),)),

    m("HC297", "SCCP pause certification: retain endorsements past their exact close",
      ["smartcontracts::isi::sccp::fast_pause::certification::tests::sccp_pause_certification_rechecks_revoked_members_and_exact_close_after_halt"],
      causes=(ExpectedFailure("endorsement windows must expire at the exact close even after a halt",
          "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause/certification/tests.rs"),)),

    m("HC298", "SCCP pause lift: ignore the supplied s0 casting-open position of the approving ballot",
      ["smartcontracts::isi::sccp::fast_pause::tests::sccp_pause_lift_compares_original_height_position_and_removes_only_the_matching_part"],
      causes=(ExpectedFailure("a resume cannot lift a pause enacted at or after its original casting-open position",
          "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause/tests.rs"),)),

    m("HC299", "SCCP fast-pause suspension: clear an already active hold",
      ["smartcontracts::isi::sccp::fast_pause::tests::sccp_pause_suspension_never_clears_active_parts_and_zero_removes_only_suspension"],
      causes=(ExpectedFailure("suspension must preserve every active fast-pause part",
          "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause/tests.rs"),)),

    m("HC306", "SCCP bundled admission: skip each signed advance state expectation",
      ["smartcontracts::isi::sccp::self_claim::bundled_tests::signed_bundle_uses_original_overlay_and_checks_each_advance_cas"],
      causes=(ExpectedFailure("SCCP bundled admission must enforce each signed advance state expectation",
          "crates/iroha_core/src/smartcontracts/isi/sccp/self_claim/bundled_tests.rs"),)),

    m("HC307", "SCCP local allocation refusal: replace the original deferral with rejection",
      ["smartcontracts::isi::sccp::self_claim::bundled_tests::exhausted_bundle_admission_preserves_original_deferral_and_retry"],
      causes=(ExpectedFailure("SCCP local allocation refusal must remain an original deferred attempt",
          "crates/iroha_core/src/smartcontracts/isi/sccp/self_claim/bundled_tests.rs"),)),

    m("HC308", "SC1 SCCP result: omit the original fixed header from ordinary voting",
      ["sumeragi::executor::publication_tests::published_execution_result_binds_the_original_header_and_body_digest"],
      causes=(ExpectedFailure("SC1 ordinary voting must bind the original finality header and body digest",
          "crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),

    m("HC309", "SC3 SCCP key change: omit native boundary rotation",
      ["smartcontracts::isi::sccp::generations::tests::key_change_before_heartbeat_requires_rotation_at_the_original_boundary"],
      causes=(ExpectedFailure("a changed native boundary committee must rotate before the heartbeat deadline",
          "crates/iroha_core/src/smartcontracts/isi/sccp/generations/tests.rs"),)),

    m("HC310", "SC10 SCCP unavailable inputs: invalidate ordinary execution instead of degrading",
      ["smartcontracts::isi::sccp::hook::tests::degraded_block_without_leaves_keeps_history_and_records_failure"],
      causes=(ExpectedFailure("missing SCCP inputs must degrade the extension without invalidating ordinary execution",
          "crates/iroha_core/src/smartcontracts/isi/sccp/hook.rs"),)),

    m("HC311", "SC11 SCCP unchanged committee: disable due heartbeat rotation",
      ["smartcontracts::isi::sccp::hook::tests::native_heartbeat_certificate_keeps_outgoing_generation_then_uses_successor"],
      causes=(ExpectedFailure("a due heartbeat must rotate the unchanged native committee",
          "crates/iroha_core/src/smartcontracts/isi/sccp/hook.rs"),)),

    m("HC312", "SC7 SCCP heartbeat: ignore the original due timestamp",
      ["smartcontracts::isi::sccp::keepalive::tests::heartbeat_due_rejects_early_progress_and_includes_the_exact_deadline"],
      causes=(ExpectedFailure("SC7 heartbeat must wait for the original inclusive deadline",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),

    m("HC313", "SC8 SCCP due work: omit the original fast-pause conclusion leg",
      ["smartcontracts::isi::sccp::keepalive::tests::governance_due_keeps_the_original_fast_pause_leg_when_heartbeat_is_disabled"],
      causes=(ExpectedFailure("SC8 due work must retain the original fast-pause conclusion leg",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),

    m("HC314", "SC16 SCCP Keepalive: admit a carrier without established due work",
      ["smartcontracts::isi::sccp::keepalive::tests::keepalive_admission_requires_established_due_work_before_assigning_exemption"],
      causes=(ExpectedFailure("SC16 Keepalive admission must reject a carrier without established due work",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),

    m("HC315", "SC13 SCCP forgery: ignore the signed result-body digest",
      ["smartcontracts::isi::sccp::forgery::tests::signed_body_digest_only_forgery_is_e4_against_original_anchor"],
      causes=(ExpectedFailure("SC13 signed D_body mismatch must remain punishable E4 evidence",
          "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/tests.rs"),)),

    m("HC316", "SC14 SCCP forgery: accept evidence outside original generation liability",
      ["smartcontracts::isi::sccp::forgery::tests::generation_lookup_and_inclusive_liability_use_captured_values_only"],
      causes=(ExpectedFailure("SC14 expired captured generation must fail E0 before signature verification",
          "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/tests.rs"),)),

    m("HC317", "SC18 SCCP forgery: replace original core anchor with outer Iroha block hash",
      ["smartcontracts::isi::sccp::forgery::tests::genuine_native_certificate_uses_core_anchor_instead_of_outer_block_hash"],
      causes=(ExpectedFailure("SC18 genuine native certificate cannot become E3 through outer block hash substitution",
          "crates/iroha_core/src/smartcontracts/isi/sccp/forgery/tests.rs"),)),

    m("HC318", "SC21 SCCP penalty: use attacker-selected certificate height for liability",
      ["sumeragi::penalties::tests::sccp_penalty_uses_captured_tuple_start_and_record_delay_without_generation_or_peer_map"],
      causes=(ExpectedFailure("SC21 forged height cannot replace original generation liability start",
          "crates/iroha_core/src/sumeragi/penalties/sccp_tests.rs"),)),

    m("HC319", "SC21 SCCP penalty: replace captured registration with current peer-key mapping",
      ["sumeragi::penalties::tests::sccp_penalty_ignores_late_peer_mapping_and_keeps_original_g6_custody"],
      causes=(ExpectedFailure("SC21 only the original captured registration remains slashable",
          "crates/iroha_core/src/sumeragi/penalties/sccp_tests.rs"),)),

    m("HC320", "SC15 SCCP unbond: omit the original generation liability barrier",
      ["smartcontracts::isi::staking::tests::sccp_liable_unbond_keeps_exact_pending_request_and_both_balances"],
      causes=(ExpectedFailure("SC15 must retain an unbond while its original SCCP generation is liable",
          "crates/iroha_core/src/smartcontracts/isi/staking_sccp_liability_tests.rs"),)),

    m("HC321", "SC15 SCCP unbond: omit the exact pending offence barrier",
      ["smartcontracts::isi::sccp::liability::tests::pending_exact_offence_survives_liability_expiry_and_only_applied_releases_it"],
      causes=(ExpectedFailure("SC15 must retain an unbond while its exact recorded SCCP penalty is pending",
          "crates/iroha_core/src/smartcontracts/isi/sccp/liability/tests.rs"),)),

    m("HC322", "SC20 SCCP liability: omit original destination-progress clearance",
      ["smartcontracts::isi::sccp::liability::tests::current_generation_and_parent_clearance_cannot_be_shortened_by_block_writes"],
      causes=(ExpectedFailure("SC20 must retain liability until original destination clearance or the progress cap",
          "crates/iroha_core/src/smartcontracts/isi/sccp/liability/tests.rs"),)),

    m("HC323", "SC25 SCCP holds: ignore the retained maximum forgery generation",
      ["smartcontracts::isi::sccp::hold::forgery_tests::forgery_floor_is_inclusive_and_u64_max_is_not_a_release_sentinel"],
      causes=(ExpectedFailure("SC25 must hold every revision whose original forgery floor is not above the maximum offence",
          "crates/iroha_core/src/smartcontracts/isi/sccp/hold/forgery_tests.rs"),)),

    m("HC324", "SC23 SCCP generation: disable missed-boundary resynchronization",
      ["smartcontracts::isi::sccp::generations::tests::resync_uses_real_native_parent_time_then_boundary_rotates_again"],
      causes=(ExpectedFailure("SC23 a missed committee change must create the original resync generation",
          "crates/iroha_core/src/smartcontracts/isi/sccp/generations/tests.rs"),)),

    m("HC325", "SC2 SCCP rotation: substitute the successor for the outgoing committee root",
      ["smartcontracts::isi::sccp::generations::tests::key_change_before_heartbeat_requires_rotation_at_the_original_boundary"],
      causes=(ExpectedFailure("SC2 boundary header must retain the outgoing committee root",
          "crates/iroha_core/src/smartcontracts/isi/sccp/generations/tests.rs"),)),

    m("HC326", "SCCP TON registration: accept caller-substituted contract code at its matching address",
      ["smartcontracts::isi::sccp::governance::registration::tests::ton_deployment_refuses_substituted_code_at_its_matching_state_init_address"],
      causes=(ExpectedFailure("SCCP TON deployment must refuse substituted code even at its matching StateInit address",
          "crates/iroha_core/src/smartcontracts/isi/sccp/governance/registration/tests.rs"),)),

    m("HC305", "SCCP genesis: permit a committee signer without an original global staking binding",
      ["smartcontracts::isi::sccp::init::tests::sccp_genesis_requires_every_original_signer_to_have_one_staking_binding"],
      causes=(ExpectedFailure("SCCP genesis must refuse any signer without its original global staking binding",
          "crates/iroha_core/src/smartcontracts/isi/sccp/init.rs"),)),

    m("HC303", "SCCP panel draw: require the committee boundary instead of the native pulse carrying height",
      ["sumeragi::epoch_beacon::producer::tests::execution_tests::sccp_panel_draw_reads_the_original_pulse_at_its_actual_carrying_height"],
      causes=(ExpectedFailure("panel draws must receive the original verified pulse at its native carrying height",
          "crates/iroha_core/src/sumeragi/epoch_beacon/producer/execution_tests.rs"),)),

    m("HC304", "SCCP clock policy: accept a budget that can recertify but never enact a pause",
      ["sumeragi::schedule::execution::tests::sccp_executed_genesis_rejects_work_budgets_that_starve_pause_enactment"],
      causes=(ExpectedFailure("genesis must reject budgets outside the current ticket, draw, six-conclusion and enactment range",
          "crates/iroha_core/src/sumeragi/schedule/execution_tests.rs"),)),

    m("HC302", "SCCP keepalive: replace the original parent pause-due set with the overlay",
      ["smartcontracts::isi::sccp::keepalive::tests::keepalive_pause_conclusion_stays_due_through_expiry_and_reads_original_parent"],
      causes=(ExpectedFailure("new fast-pause work cannot replace the original parent due-work observation",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),

    m("HC301", "SCCP fast-pause enactment: ignore previously occupied block leaves",
      ["smartcontracts::isi::sccp::fast_pause::certification::tests::sccp_pause_controls_preflight_capacity_nonce_and_every_live_part_before_effects"],
      causes=(ExpectedFailure("every fast-pause control must fit the remaining original block leaf capacity",
          "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause/certification/tests.rs"),)),

    m("HC300", "SCCP panel execution: rearm a consumed direct signed instruction",
      ["state::sccp_forgery_entrypoint::tests::pause_direct_source_binds_each_signed_slot_and_cannot_be_rearmed_or_substituted"],
      causes=(ExpectedFailure("a consumed signed panel instruction cannot be rearmed",
          "crates/iroha_core/src/state/sccp_forgery_entrypoint/tests.rs"),)),

    m("HC292", "SCCP generation pruning: retire a generation with a pending original penalty",
      ["smartcontracts::isi::sccp::pruning::tests::pruning_keeps_pending_exact_generation_until_penalty_is_applied"],
      causes=(ExpectedFailure("pruning must retain a generation with an exact Pending SCCP penalty",
          "crates/iroha_core/src/smartcontracts/isi/sccp/pruning/tests.rs"),)),

    m("HC293", "SCCP anchor pruning: delete roots at or above the retained generation boundary",
      ["smartcontracts::isi::sccp::pruning::tests::pruning_anchor_boundary_uses_minimum_retained_start_and_is_strict"],
      causes=(ExpectedFailure("pruning must retain a chunk ending at the minimum retained generation start",
          "crates/iroha_core/src/smartcontracts/isi/sccp/pruning/tests.rs"),)),

    m("HC289", "SCCP reconciliation: let claims consume pending refund backing",
      ["smartcontracts::isi::sccp::settle::tests::reconciliation_reserves_refunds_and_later_claims_exhaust_only_priced_backing"],
      causes=(ExpectedFailure("reconciled claim must preserve pending refund backing",
          "crates/iroha_core/src/smartcontracts/isi/sccp/settle/tests.rs"),)),

    m("HC290", "SCCP reconciliation: advance face accounting after a refused credit",
      ["smartcontracts::isi::sccp::settle::tests::reconciliation_pending_credit_retry_recomputes_rounding_without_spending_face"],
      causes=(ExpectedFailure("refused reconciled credit must not advance settled face",
          "crates/iroha_core/src/smartcontracts/isi/sccp/settle/tests.rs"),)),

    m("HC1060", "SCCP reconciliation: keep a cut that the governed replacement client contradicts",
      ["smartcontracts::isi::sccp::reconciliation::tests::freeze_and_reinitialization_restart_grace_without_extending_the_source_cut"],
      causes=(ExpectedFailure("a contradicting replacement supplies the cut",
          "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation/tests.rs"),)),

    m("HC1151", "SCCP share round: sign a block that this node does not hold durably",
      ["sumeragi::finality::outbound::tests::a_block_that_only_a_peer_holds_is_not_signed"],
      causes=(ExpectedFailure("R1 must refuse a block that only a peer holds",
          "crates/iroha_core/src/sumeragi/finality/outbound/tests.rs"),)),
    m("HC1152", "SCCP share round: sign the view of the stored commit certificate",
      ["sumeragi::finality::outbound::tests::nodes_with_certificates_of_different_views_sign_one_value"],
      causes=(ExpectedFailure("R2 must sign the origin view of the header",
          "crates/iroha_core/src/sumeragi/finality/outbound/tests.rs"),)),
    m("HC1153", "SCCP share round: ask for shares although the committee votes with BLS",
      ["sumeragi::finality::outbound::tests::bls_votes_need_no_shares"],
      causes=(ExpectedFailure("R4 must leave heights with BLS votes alone",
          "crates/iroha_core/src/sumeragi/finality/outbound/tests.rs"),)),
    m("HC1154", "SCCP share round: aggregate every share instead of the quorum",
      ["sumeragi::finality::outbound::tests::an_aggregate_has_exactly_the_quorum_of_the_lowest_positions"],
      causes=(ExpectedFailure("R5 must aggregate exactly the quorum",
          "crates/iroha_core/src/sumeragi/finality/outbound/tests.rs"),)),
    m("HC1155", "SCCP share round: take a share without checking its signature",
      ["sumeragi::finality::outbound::tests::only_the_signature_of_its_own_position_over_this_block_is_a_share"],
      causes=(ExpectedFailure("R5 must refuse a wrong share",
          "crates/iroha_core/src/sumeragi/finality/outbound/tests.rs"),)),
    m("HC1156", "SCCP share round: sign another value for a recorded height",
      ["sumeragi::finality::outbound::signer::tests::a_restarted_seat_signs_only_the_recorded_value_again"],
      causes=(ExpectedFailure("R3 must refuse another value for a recorded height",
          "crates/iroha_core/src/sumeragi/finality/outbound/signer/tests.rs"),)),
    m("HC1157", "SCCP share round: keep an aggregate without the destination check",
      ["sumeragi::finality::outbound::tests::a_forged_aggregate_is_refused"],
      causes=(ExpectedFailure("R7 must refuse what a destination refuses",
          "crates/iroha_core/src/sumeragi/finality/outbound/tests.rs"),)),
    m("HC1158", "SCCP share round: stop at a block that cannot be read",
      ["sumeragi::finality::outbound::round::tests::an_unreadable_height_does_not_hold_up_the_others"],
      causes=(ExpectedFailure("one unreadable block must not hold up the others",
          "crates/iroha_core/src/sumeragi/finality/outbound/round/tests.rs"),)),
    m("HC1159", "SCCP share round: stop at a height whose shares make no certificate",
      ["sumeragi::finality::outbound::round::tests::a_height_without_a_valid_certificate_does_not_hold_up_the_next"],
      causes=(ExpectedFailure("one bad certificate must not stop the next",
          "crates/iroha_core/src/sumeragi/finality/outbound/round/tests.rs"),)),
    m("HC1160", "SCCP share round: end a seat at a passing storage failure",
      ["sumeragi::finality::outbound::seat::tests::a_passing_storage_failure_costs_a_pause_and_not_the_seat"],
      causes=(ExpectedFailure("a passing storage failure must not end the seat",
          "crates/iroha_core/src/sumeragi/finality/outbound/seat/tests.rs"),)),
    m("HC1161", "SCCP share round: give a stranger the queue of a registered peer",
      ["sumeragi::finality::outbound::inbox::tests::a_flood_of_strangers_takes_no_place_of_a_validator"],
      causes=(ExpectedFailure("strangers must not fill the queues",
          "crates/iroha_core/src/sumeragi/finality/outbound/inbox/tests.rs"),)),

    m("HC276", "SCCP EVM registration: omit the exact locked CREATE2 destination-address check",
      ["smartcontracts::isi::sccp::governance::registration::tests::evm_address_binds_original_identity_network_pin_revision_and_cap"],
      causes=(ExpectedFailure("SCCP EVM deployment must bind exact locked CREATE2 address",
          "crates/iroha_core/src/smartcontracts/isi/sccp/governance/registration/tests.rs"),)),

    m("HC277", "Shared Keepalive: accept a second carrier in one block",
      ["smartcontracts::isi::sccp::keepalive::tests::keepalive_k1_counts_carriers_independently_of_outcomes"],
      causes=(ExpectedFailure("K1 must reject every second Keepalive",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),
    m("HC278", "Shared Keepalive: continue heartbeat after two degraded parent heights",
      ["smartcontracts::isi::sccp::keepalive::tests::keepalive_k2_uses_parent_heartbeat_and_degraded_run"],
      causes=(ExpectedFailure("K2 must stop after two degraded parent heights",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),
    m("HC279", "Shared Keepalive: ignore signed authority and empty fee-intent shape",
      ["smartcontracts::isi::sccp::keepalive::tests::keepalive_k3_k5_require_standalone_ed25519_due_time_and_empty_fee"],
      causes=(ExpectedFailure("K3 must reject fee-bearing Keepalive",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),
    m("HC280", "Shared Keepalive: retain carriers older than half the agreed lag",
      ["smartcontracts::isi::sccp::keepalive::tests::keepalive_k4_refreshes_after_half_lag_and_preserves_boundary"],
      causes=(ExpectedFailure("K4 must replace a carrier older than half the maximum lag",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),
    m("HC281", "Shared clock: omit uncertified stale due-work refusal",
      ["smartcontracts::isi::sccp::keepalive::tests::keepalive_ct5_stale_due_work_is_a_local_refusal"],
      causes=(ExpectedFailure("CT5 must refuse stale uncertified due work",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),
    m("HC282", "Shared clock: apply local wall-clock refusal to certified execution",
      ["smartcontracts::isi::sccp::keepalive::tests::keepalive_ct5_certified_execution_ignores_the_local_wall_clock"],
      causes=(ExpectedFailure("CT5 must exempt genuine certified execution",
          "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive/tests.rs"),)),

    m("HC275", "Native append: discard the original physical State authority read release",
      ["state::tests::publication_effect_manifest_tests::original_append_driver_retains_manifest_release_without_timer_or_foreign_wake"],
      causes=(ExpectedFailure("the original append scheduler must retain its physical State release",
          "crates/iroha_core/src/state/publication_effect_manifest_tests.rs"),)),

    m("HC274", "Kura publication cleanup: notify before enclosing original State owners release",
      ["state::tests::publication_effect_kura_tests::original_kura_partial_refusal_callbacks_follow_all_state_siblings",
       "state::tests::publication_effect_kura_tests::original_kura_success_callbacks_follow_all_state_siblings",
       "state::tests::publication_effect_kura_tests::original_kura_unwind_callbacks_follow_all_state_siblings"],
      causes=tuple(ExpectedFailure("original Kura notifications must wait for complete State cleanup",
          "crates/iroha_core/src/state/publication_effect_kura_tests.rs") for _ in range(3))),

    m("HC273", "Lifecycle preflight: discard the original manifest writer refusal",
      ["state::tests::publication_effect_manifest_tests::signed_lifecycle_manifest_writer_refusal_retains_preflight_and_original_retry"],
      causes=(ExpectedFailure("the signed manifest preflight must retain its original local refusal",
          "crates/iroha_core/src/state/publication_effect_manifest_tests.rs"),)),

    m("HC272", "State publication: make original effect-index contention irreversible before visibility",
      ["state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::effect_retry_tests::actual_state_effect_reader_refusal_retains_original_and_retries_after_release",
       "state::acquisition_fixture_tests::direct_commit_musubi_scratch_tests::effect_retry_tests::actual_state_effect_writer_refusal_retains_original_and_retries_after_release",
       "state::tests::publication_effect_lifecycle_tests::signed_lifecycle_index_refusal_precedes_geometry_and_replays_final_cursor_journal"],
      causes=(ExpectedFailure("the original index blocker must defer before visibility",
          "crates/iroha_core/src/state/publication_effect_retry_tests.rs"),
          ExpectedFailure("the original index blocker must defer before visibility",
          "crates/iroha_core/src/state/publication_effect_retry_tests.rs"),
          ExpectedFailure("the signed lifecycle index blocker must defer before geometry",
          "crates/iroha_core/src/state/publication_effect_lifecycle_tests.rs"))),

    m("HC271", "Begin delivery: skip original source revalidation after funded Prepare admission",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::begins::native_amx_begin_delivery_final_namespace_refusal_preserves_original_instruction"],
      causes=(ExpectedFailure("source namespace must be rechecked after instruction admission",
          "crates/iroha_core/src/sumeragi/amx/native/tests/paid_borrowed_custody/begins.rs"),)),

    m("HC267", "Decision delivery: skip original source revalidation after funded instruction admission",
      ["sumeragi::amx::native::tests::paid_borrowed_custody::native_amx_decision_delivery_final_namespace_refusal_preserves_original_instruction"],
      causes=(ExpectedFailure("Decision delivery must recheck original namespace after instruction admission",
          "crates/iroha_core/src/sumeragi/amx/native/tests/paid_borrowed_custody.rs"),)),

    m("HC886", "Lane queue scan: restart an ineligible bounded window at the FIFO front",
      ["sumeragi::lanes::executor::queue_lease_tests::lane_scan_survives_a_saturated_prefix_and_competing_global_reads"],
      causes=(ExpectedFailure("an independent lane must reach its own original admission behind a saturated prefix",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),)),

    m("HC887", "Lane queue selection: authorize a retiring worker solely by lane ID",
      ["sumeragi::lanes::executor::queue_lease_tests::stale_lane_worker_cannot_select_or_lend_recreated_lane_work"],
      causes=(ExpectedFailure("a retired worker must not receive a replacement incarnation's queue inputs",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),)),

    m("HC888", "Lane queue clock: wait on another route's future input",
      ["sumeragi::lanes::executor::queue_lease_tests::lane_clock_ignores_future_inputs_routed_elsewhere"],
      causes=(ExpectedFailure("another route's future input must not arm this lane's clock",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),)),

    m("HC873", "Lane queue scan: report empty after a replacement loses an admission wake",
      ["sumeragi::lanes::executor::queue_lease_tests::lane_scan_retries_new_admissions_after_a_view_change"],
      causes=(ExpectedFailure("a replacement build cannot report EMPTY past a new admission",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),)),
    m("HC877", "Lane first signature: ignore withdrawal during signed row authoring",
      ["sumeragi::lanes::executor::queue_lease_tests::lane_first_signature_rechecks_original_admission_after_signed_row_authoring"],
      causes=(ExpectedFailure("lane signature cannot borrow a later admission of the original input",
          "crates/iroha_core/src/sumeragi/lanes/executor/queue_lease_tests.rs"),)),
    m("HC878", "Lane commit: retain the funded builder until the next leader turn",
      ["sumeragi::lanes::executor::tests::builds_executes_commits_and_deduplicates"],
      causes=(ExpectedFailure("lane commit must release the completed builder before the next proposal",
          "crates/iroha_core/src/sumeragi/lanes/executor.rs"),)),
    m("HC883", "Fresh Global replacement: repeat the full certified backlog on every view",
      ["sumeragi::executor::payload_owner::tests::fresh_replacement_bounds_certified_backlog_and_reuses_its_original_prefix"],
      causes=(ExpectedFailure("a fresh replacement must bound the certified backlog",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-original-lane-merge-test",
          join_source="crates/iroha_core/src/sumeragi/lanes/merge_tests.rs",
          join_message="original lane fixture: Any { .. }"),)),

    m("HC884", "Retired public lane: ignore the first missing certificate after a full outage",
      ["sumeragi::lanes::runner::history::tests::first_missing_height_requires_an_authenticated_historical_status"],
      causes=(ExpectedFailure("a lagging peer needs the retired lane's first commit certificate",
          "crates/iroha_core/src/sumeragi/lanes/runner/history/tests.rs"),)),

    m("HC891", "Start evidence retention while a settlement still holds the lane",
      ["sumeragi::lanes::custody::tests::settlement_hold_defers_custody_clocks_until_actual_removal"],
      causes=(ExpectedFailure("a held lane cannot start its evidence clock",
          "crates/iroha_core/src/sumeragi/lanes/custody/tests.rs"),)),

    m("HC892", "Reject authenticated retirement after a settlement hold",
      ["sumeragi::runtime_availability::history::retired::tests::selection_rejects_gaps_private_records_and_post_retirement_merges"],
      causes=(ExpectedFailure("a certified release after the scheduled height must retire the held lane",
          "crates/iroha_core/src/sumeragi/runtime_availability/history/retired.rs"),)),

    m("HC893", "Reclaim an incarnation released in the undo generation",
      ["sumeragi::lanes::store::retirement::tests::bundle_release_at_the_undo_boundary_still_pins_the_original_incarnation"],
      causes=(ExpectedFailure("the original lane remained held until the undo generation",
          "crates/iroha_core/src/sumeragi/lanes/store/retirement/tests.rs"),)),

    m("HC894", "Allow merges after the scheduled height of a held lane",
      ["sumeragi::lanes::merge::storage_tests::held_lane_cannot_extend_its_frontier_after_retirement"],
      causes=(ExpectedFailure("a settlement hold cannot extend the original merge window",
          "crates/iroha_core/src/sumeragi/lanes/merge_storage_tests.rs"),)),

    m("HC895", "Discard the original history scan when a Global append races a carrier read",
      ["sumeragi::runtime_availability::history::capture_tests::concurrent_append_retries_the_original_carrier_but_stable_absence_fails"],
      causes=(ExpectedFailure("a concurrent append must preserve the original history scan",
          "crates/iroha_core/src/sumeragi/runtime_availability/history.rs"),)),

    m("HC259", "Proposer clock: select future signed inputs on Global and routing lanes",
      ["sumeragi::payload::resource_contract_tests::proposer_clock_selection_retains_future_signed_inputs_until_the_exact_time",
       "sumeragi::payload::resource_contract_tests::lane_proposer_clock_selection_preserves_future_inputs_and_resumes_after_advance"],
      causes=(ExpectedFailure("global proposer must leave future signed input queued",
          "crates/iroha_core/src/sumeragi/payload/resource_contract_tests.rs"),
          ExpectedFailure("lane proposer must leave future signed input queued",
          "crates/iroha_core/src/sumeragi/payload/resource_contract_tests.rs"))),

    m("HC268", "Routing lane executor: omit the uncertified effective-clock guard",
      ["sumeragi::lanes::executor::native_decode_tests::signed_lane_clock_retains_original_admission_until_exact_boundary_and_certified_replay"],
      causes=(ExpectedFailure("uncertified lane must wait at its authenticated effective clock boundary",
          "crates/iroha_core/src/sumeragi/lanes/executor/native_decode_tests.rs"),)),

    m("HC269", "Routing lane builder: publish before its authenticated effective timestamp",
      ["sumeragi::lanes::executor::tests::lane_builder_effective_clock_retains_original_payload_across_clock_rewind"],
      causes=(ExpectedFailure("lane builder must retain its original effective timestamp before publication",
          "crates/iroha_core/src/sumeragi/lanes/executor.rs"),)),

    m("HC264", "Routing lane builder: collapse future-only clock wait into an empty payload",
      ["sumeragi::lanes::executor::tests::future_only_lane_work_retries_without_an_empty_answer_or_new_traffic"],
      causes=(ExpectedFailure("future-only lane work must retry instead of reporting an empty payload",
          "crates/iroha_core/src/sumeragi/lanes/executor.rs"),)),

    m("HC1122", "Proposer clock: take an output kept before its time for a later view",
      ["sumeragi::executor::payload_owner::tests::output_kept_before_its_time_is_never_lent_to_a_later_view"],
      causes=(ExpectedFailure("a later view must build its own output, not take one kept for an earlier view",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }"),)),

    m("HC260", "Proposer clock: publish original canonical payload before its clock boundary",
      ["sumeragi::executor::payload_owner::tests::proposer_clock_retains_final_input_and_canonical_output_until_due",
       "sumeragi::executor::payload_owner::tests::proposer_clock_retains_certified_lane_floor_and_completed_original"],
      causes=tuple(ExpectedFailure(message,
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread=worker,
          join_source=join_source,
          join_message=join_message) for message, worker, join_source, join_message in (
              ("canonical payload clock must wait after its signed input becomes due",
               "sumeragi-publication-test",
               "crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
               "publication worker fixture: Any { .. }"),
              ("canonical lane merge floor must wait without empty or unrelated work",
               "sumeragi-original-lane-merge-test",
               "crates/iroha_core/src/sumeragi/lanes/merge_tests.rs",
               "original lane fixture: Any { .. }")))),

    m("HC253", "Native parent journal retry: classify unavailable original path bindings as corrupt history",
      ["sumeragi::executor::payload_owner::tests::retained_partial_payload_refuses_missing_original_parent_and_resumes_same_paid_wire",
       "sumeragi::executor::payload_owner::tests::retained_partial_payload_refuses_substituted_original_parent_and_resumes_same_paid_wire"],
      causes=tuple(ExpectedFailure("original parent journal unavailability remains retryable",
          "crates/iroha_core/src/sumeragi/executor/payload_owner.rs",
          worker_thread="sumeragi-publication-test",
          join_source="crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
          join_message="publication worker fixture: Any { .. }") for _ in range(2))),


    m("HC254", "Lane geometry completion: retire original physical owners without final authentication",
      ["state::tests::geometry_completion_tests::completed_publication_refuses_substituted_journal_namespace_and_retries_original_owner",
       "state::tests::geometry_completion_tests::prepublication_refuses_substituted_tiered_directory_and_retries_original_owner",
       "state::tests::geometry_completion_tests::completed_publication_refuses_substituted_tiered_directory_and_retries_original_owner"],
      causes=tuple(ExpectedFailure(cause, "crates/iroha_core/src/state/geometry_completion_tests.rs")
          for cause in ("completed publication refuses a substituted original journal namespace",
                        "publication refuses a substituted original tiered directory",
                        "publication refuses a substituted original tiered directory"))),

    m("HC255", "Lane geometry retry: reopen completed tiered progress before an identity refusal",
      ["state::tests::geometry_completion_tests::completed_retry_preserves_original_applied_progress_on_tiered_identity_refusal"],
      causes=(ExpectedFailure("completed tiered refusal preserves original forward progress",
          "crates/iroha_core/src/state/geometry_completion_tests.rs"),)),

    m("HC256", "Lane geometry completion: accept a different original configured baseline",
      ["state::tests::geometry_completion_tests::completed_publication_refuses_changed_baseline_and_retries_original_owner"],
      causes=(ExpectedFailure("completed publication refuses a changed original configured baseline",
          "crates/iroha_core/src/state/geometry_completion_tests.rs"),)),

    m("HC989", "FI assertion: install the replicated decode ceiling as a caller scope outside the observer",
      ["smartcontracts::isi::asset_fi_context::bounds_tests::fi_assertion_ceiling_refusal_is_a_verdict_and_a_caller_scope_still_defers"],
      # This selector runs alone. Pin the entire first line, including which
      # enclosing scope and resource actually refused the oversize fixture.
      causes=(ExpectedFailure(
          "the replicated FI ceiling deferred: Deferred(ExecutionDeferred { cause: "
          "DecodeDeferred(DecodeLocalRefusal { original: Enclosing(ScopedDecodeResourceError { "
          "resource: FieldLengthExceeded { length: 1048585, limit: 1048576 }, "
          "family: BudgetFamily { counters: Owned(DecodeBudgetCounters { attempt: 0, "
          "total_elements: 0, total_allocated_bytes: 0 }), attempt: 0 }, layer: 0, "
          "identity: BoundaryIdentity { root: 7, boundary: 7 } }) }), phase: None })",
          "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs"),)),

]


# Model resource-custody rules execute only in the owning DataModel unit-test crate.
MODEL_MUTATIONS = [
    m("DM59", "materialize the frozen preparation while hashing a transition",
      ["nexus::committee::tests::transition_id_streams_the_exact_bare_preparation_without_output_scratch"],
      causes=(ExpectedFailure("transition identity must stream the original preparation without an output buffer",
          "crates/iroha_data_model/src/nexus/committee.rs"),)),

    m("DM54", "Prepared canonical block counter refusal discards original construction",
      ["block::prepared_signatures::tests::prepared_block_counter_physical_refusals_keep_original_charges_prefix_source_and_retry"],
      causes=(ExpectedFailure("prepared block constructor refusal must retain both original counter charges", "crates/iroha_data_model/src/block/prepared_signatures/tests.rs"),)),

    m("DM53", "Producer parent-QC copy accepts an equal-wire replacement parent control",
      ["consensus::parent_service::prepared::tests::producer_copy_binds_actual_parent_control_pool_and_unchanged_vec_wire"],
      causes=(ExpectedFailure("producer copy must bind the actual original parent control", "crates/iroha_data_model/src/consensus/parent_service/tests.rs"),)),

    m("DM50", "Admitted parent-QC clone recopies untrusted bytes",
      ["consensus::parent_service::prepared::tests::parent_service_owner_keeps_vec_wire_json_and_exact_admitted_clone"],
      causes=(ExpectedFailure("parent-QC clone must retain the original immutable byte owner", "crates/iroha_data_model/src/consensus/parent_service/tests.rs"),)),

    m("DM51", "Prepared parent-QC ignores complete source identity",
      ["consensus::parent_service::prepared::tests::parent_service_source_and_capacity_retry_preserve_original_full_frame_pool_and_layout"],
      causes=(ExpectedFailure("parent-QC custody must bind bytes outside the selected field", "crates/iroha_data_model/src/consensus/parent_service/tests.rs"),)),

    m("DM52", "Outer field-5 retry replaces completed parent-QC custody",
      ["block::prepared_signatures::tests::parent_service_tests::field5_parent_service_survives_later_action_refusal_with_exact_original_cut_and_retry"],
      causes=(ExpectedFailure("outer retry must retain parent-QC custody and original release cut", "crates/iroha_data_model/src/block/prepared_signatures/tests/parent_service_tests.rs"),)),

    m("DM49", "Payload field 5 discards retained partial action preparation on retry",
      ["block::prepared_signatures::tests::penalty_action_tests::field5_penalty_refusal_retains_original_prefix_pool_and_exact_retry"],
      causes=(ExpectedFailure("field 5 retry must retain the original partial action owner and release cut", "crates/iroha_data_model/src/block/prepared_signatures/tests/penalty_action_tests.rs"),)),

    m("DM48", "Payload field 5 bypasses original native action custody",
      ["block::prepared_signatures::tests::penalty_action_tests::field5_penalty_actions_keep_canonical_wire_and_original_shared_graph"],
      causes=(ExpectedFailure("field 5 must retain the original admitted action graph", "crates/iroha_data_model/src/block/prepared_signatures/tests/penalty_action_tests.rs"),)),

    m("DM45", "native penalty action custody: deep-copy an admitted immutable graph",
      ["consensus::penalty_actions::prepared::tests::penalty_action_owner_preserves_sole_wire_schema_json_and_original_shared_graph"],
      causes=(ExpectedFailure("admitted penalty action clone must retain the original graph", "crates/iroha_data_model/src/consensus/penalty_actions/prepared/tests.rs"),)),
    m("DM46", "native penalty action custody: ignore changed complete original source",
      ["consensus::penalty_actions::prepared::tests::penalty_action_source_binds_full_original_frame_pool_and_layout"],
      causes=(ExpectedFailure("penalty action custody must bind the full original source", "crates/iroha_data_model/src/consensus/penalty_actions/prepared/tests.rs"),)),
    m("DM47", "native penalty action custody: discard partial leaf backing on retry",
      ["consensus::penalty_actions::prepared::tests::penalty_action_original_partial_refusal_retains_exact_prefix_pool_and_retry"],
      causes=(ExpectedFailure("partial penalty retry must retain exact original refusal and release cut", "crates/iroha_data_model/src/consensus/penalty_actions/prepared/tests.rs"),)),
    m("DM1", "AMX instruction custody: deep-copy the original funded instruction graph",
      ["isi::amx_owner::tests::original_amx_instruction_clone_retains_exact_graph_and_pool_through_last_reader"]),
    m("DM2", "AMX proof custody: omit the actual Begin participant allocation from admission",
      ["isi::amx_owner::tests::original_amx_instruction_admits_complete_actual_layouts_before_copy_and_retries_same_pool"]),
    m("DM3", "AMX instruction custody: retain the final additional ledger instead of refunding its exact credit",
      ["isi::amx_owner::tests::original_amx_instruction_last_owner_destroys_fields_and_refunds_exact_ledger"]),
    m("DM4", "AMX Begin source scan: skip the canonical participant field payload context",
      ["sumeragi_amx::allocation::tests::original_begin_record_scan_preserves_canonical_depth_refusal_and_exact_retry"]),
    m("DM5", "AMX transaction identity: reconstruct the canonical frame as heap scratch",
      ["amx_prepare_streaming_allocations::observer_counts_all_three_allocation_routes_and_resets_after_unwind",
       "amx_prepare_streaming_allocations::transaction_id_streaming_matches_canonical_frames_without_heap_allocations"]),
    m("DM6", "AMX Begin matching: reconstruct a heap-owning Begin instead of borrowing its original fields",
      ["amx_prepare_streaming_allocations::observer_counts_all_three_allocation_routes_and_resets_after_unwind",
       "amx_prepare_streaming_allocations::begin_matches_borrows_original_graph_without_heap_allocations"]),
    m("DM7", "Native AMX monetary effects: materialize the canonical leg frame as unfunded heap scratch",
      ["amx_prepare_streaming_allocations::observer_counts_all_three_allocation_routes_and_resets_after_unwind",
       "amx_prepare_streaming_allocations::native_transfer_effects_stream_exact_monetary_fields_without_heap_allocations"]),
    m("DM8", "AMX deadline custody: consume pending source before every decision record succeeds",
      ["sumeragi_amx::tests::sumeragi_amx_expiry_refusal_and_unwind_preserve_original_pending_graph"]),
    m("DM9", "AMX record encoding: erase the original physical allocation refusal",
      ["sumeragi_amx::tests::sumeragi_amx_encoding_keeps_exact_physical_allocator_refusal"]),
    m("DM10", "pinned genesis: repeat completed canonical authentication over the original body",
      ["sumeragi_finality::genesis_dataspace::tests::pinned_signed_genesis_uses_one_original_decode_and_retains_metadata"]),
    m("DM11", "pinned genesis: erase original binary decoder refusal provenance",
      ["sumeragi_finality::genesis_dataspace::tests::pinned_signed_genesis_preserves_original_binary_refusal"]),
    m("DM12", "pinned genesis: erase original signed JSON decoder refusal provenance",
      ["sumeragi_finality::genesis_dataspace::tests::pinned_signed_genesis_preserves_original_json_refusal_and_retry"]),
    m("DM13", "consensus fingerprint: reopen completed authenticated metadata",
      ["sumeragi_finality::tests::consensus_fingerprint_reuses_original_authenticated_metadata_under_one_pass_budget"]),
    m("DM14", "initial chain parameters: reopen constructor-authenticated metadata",
      ["sumeragi_finality::tests::initial_chain_parameters_reuses_constructor_authenticated_metadata_under_one_pass_budget"]),


    m("DM15", "original signed genesis policy: repeat completed exact instruction decoding",
      ["sumeragi_finality::genesis::original_policy::tests::original_completed_policy_survives_metadata_refusal_without_another_decode"]),

    m("DM16", "signed epoch validation: reconstruct a temporary owning generation roster",
      ["sumeragi::epoch::tests::epoch_validation_retains_original_signed_roster_without_generation_allocation"]),
    m("DM17", "NPoS validation: reconstruct fixed synthetic identity during original record transfer",
      ["parameter::system::npos_json::tests::admitted_npos_record_moves_exact_original_quantity_backing_and_funded_charge_ledger",
       "parameter::system::tests::sumeragi_npos_synthetic_identity_is_exact_and_validation_never_allocates",
       "nexus::committee::tests::frozen_policy_validation_borrows_fixed_synthetic_identity_without_allocation"]),

    m("DM18", "committee readiness: reconstruct a temporary owning generation roster",
      ["nexus::committee::tests::public_readiness_borrows_original_roster_with_only_canonical_transcript_work"]),
    m("DM19", "committee Activate validation: reconstruct a temporary owning generation roster",
      ["nexus::committee::tests::public_activation_borrows_original_generation_beyond_existing_readiness_work"]),
    m("DM20", "multisig contract recognition: turn original scoped JSON refusal into nonmatch",
      ["smart_contract::multisig_call::tests::canonical_recognition_preserves_original_scoped_refusal_and_same_envelope_retry"]),
    m("DM55", "account key admission: erase the key decoder's original resource fields and scope",
      ["account::curve::tests::admit_public_key_keeps_the_key_decoders_original_resource_cause"]),
    m("DM56", "account literal JSON reservation: replace the original scoped refusal with a fieldless bound",
      ["account::json_tests::canonical_account_json_preserves_original_refusal_fields_scope_and_retry"]),
    m("DM57", "numeric I105 readings: convert the remaining readings after one meets the resource bound",
      ["account::commitment::tests::numeric_sentinels_meet_the_resource_bound_before_any_conversion"]),
    m("DM63", "Activate a homogeneous committee from another voting suite",
      ["sumeragi::epoch::tests::activation_preserves_the_genesis_voting_suite"],
      causes=(ExpectedFailure("activation must preserve the native voting suite",
          "crates/iroha_data_model/src/sumeragi/epoch/tests.rs"),)),
    m("DM66", "Activate without a prior certified preparation",
      ["sumeragi_finality::preparation::tests::activation_and_cancellation_settle_the_exact_frozen_election"],
      causes=(ExpectedFailure("activation requires the exact certified preparation",
          "crates/iroha_data_model/src/sumeragi_finality/preparation.rs"),)),
    m("DM65", "Apply a voting order outside its scheduled election",
      ["sumeragi::epoch::tests::voting_upgrade_is_bound_to_the_network_and_a_single_election"],
      causes=(ExpectedFailure("a voting order applies only at its exact selection epoch",
          "crates/iroha_data_model/src/sumeragi/epoch/tests.rs"),)),
    m("DM64", "Freeze a valid target using another voting suite",
      ["sumeragi::epoch::tests::frozen_preparation_preserves_the_genesis_voting_suite"],
      causes=(ExpectedFailure("preparation must preserve the native voting suite",
          "crates/iroha_data_model/src/sumeragi/epoch/tests.rs"),)),
    m("DM58", "numeric I105 readings: record an allocator refusal as an undecodable reading and convert the rest",
      ["account::commitment::tests::numeric_conversion_refusal_ends_the_parse_before_a_later_reading"]),
    m("DM60", "I105 scratch: replace an allocator refusal with the intrinsic symbol bound",
      ["account::commitment::tests::i105_allocation_failure_preserves_the_refused_layout_and_exact_retry"],
      causes=(ExpectedFailure("I105 allocation failure must preserve the original limb layout",
          "crates/iroha_data_model/src/account/commitment.rs"),)),

    m("DM25", "persisted AccountId storage keys: erase original typed refusal at canonical delegation",
      ["json_key_codec::tests::account_storage_keys_preserve_original_refusal_fields_scope_and_retry"]),
    m("DM26", "persisted role assignment keys: erase original account refusal at canonical delegation",
      ["role::native_assignment_tests::role_assignment_storage_keys_preserve_original_account_refusal_and_retry"]),
    m("DM27", "Kaigi participant metadata: erase original typed refusal at canonical map delegation",
      ["kaigi::tests::kaigi_participant_metadata_preserves_original_account_refusal_and_canonical_map"]),
    m("DM28", "instruction archive: retry after original borrowed-pair refusal",
      ["isi::instruction_decode_refusal_tests::archived_instruction_refusal_stops_without_allocating_an_owned_pair_retry"]),
    m("DM29", "instruction slice: erase original scoped resource refusal",
      ["isi::instruction_decode_refusal_tests::instruction_slice_retains_original_scoped_refusal_and_retry"]),
    m("DM30", "instruction JSON: stringify original nested binary refusal",
      ["isi::instruction_decode_refusal_tests::instruction_json_retains_original_scoped_refusal_and_retry"]),
    m("DM31", "instruction base64: omit cumulative scratch admission",
      ["isi::instruction_decode_refusal_tests::instruction_base64_scratch_is_admitted_before_decode_and_retries_original_input"]),
    m("DM32", "structured asset instructions: erase original canonical account refusal",
      ["isi::instruction_decode_refusal_tests::structured_asset_instructions_preserve_original_account_refusal_and_retry"]),

    m("DM34", "epoch validation cache: reconstruct an owning canonical epoch snapshot",
      ["sumeragi_finality::epoch_graph::validation_tests::epoch_scope_retains_exact_context_without_a_hidden_heap_graph"],
      causes=(
          ExpectedFailure('epoch cache adds no heap graph beyond original context validation', 'crates/iroha_data_model/src/sumeragi_finality/epoch_graph/validation_tests.rs'),
      )),

    m("DM61", "AMX admission: reject a full table before considering the certified height",
      ["sumeragi_amx::tests::sumeragi_amx_full_prepare_reclaims_only_obsolete_rows_after_host_success",
       "sumeragi_amx::tests::sumeragi_amx_full_held_table_reclaims_only_expired_decisions"],
      causes=(ExpectedFailure("the certified Begin must admit the host attempt before reclaiming a closed row",
          "crates/iroha_data_model/src/sumeragi_amx/tests.rs"),
          ExpectedFailure("the certified Decision must reclaim the expired held row",
          "crates/iroha_data_model/src/sumeragi_amx/tests.rs"))),
    m("DM62", "AMX handoff: accept a previous-epoch block without its exact boundary",
      ["sumeragi_amx::tests::sumeragi_amx_tracker_hands_off_epoch_by_epoch"],
      causes=(ExpectedFailure("a certified non-boundary must not become a stale handoff",
          "crates/iroha_data_model/src/sumeragi_amx/tests.rs"),)),
    m("DM35", "AMX decisions: discard authenticated authority while Yes escrow remains unresolved",
      ["sumeragi_amx::tests::sumeragi_amx_delayed_decisions_survive_three_rotations_and_restart"]),

    m("DM36", "committed clock drift: omit the CT4 protocol bound",
      ["parameter::system::tests::clock_drift_bound_accepts_exact_limit_and_rejects_excess_without_overflow"]),
    m("DM37", "committed due-work policy: omit combined drift/cadence margin and overflow checks",
      ["parameter::system::tests::due_work_policy_checks_combined_margin_and_overflow_without_local_clock"]),
    m("DM38", "AMX debit approval: trust a permission cut under a foreign authenticated root",
      ["sumeragi_amx::approval_proof::tests::exact_debit_approval_rejects_substituted_roots_terms_relays_schema_and_permission_preimages"]),
    m("DM39", "last Yes ignores signed ledger-time expiry",
      ["sumeragi_amx::tests::time_tests::sumeragi_amx_time_boundary_is_exclusive_and_height_boundary_inclusive"], causes=(ExpectedFailure("late Yes must never decide Commit",
          "crates/iroha_data_model/src/sumeragi_amx/time_tests.rs"),)),
    m("DM40", "time expiry mutates a pending decision before its original writer accepts",
      ["sumeragi_amx::tests::time_tests::sumeragi_amx_time_expiry_preserves_all_pending_rows_on_writer_refusal"], causes=(ExpectedFailure("failed witness publication cannot prune time-expired obligations",
          "crates/iroha_data_model/src/sumeragi_amx/time_tests.rs"),)),

    m("DM41", "compute price bounds: cap the observed delta to the bound domain",
      ["compute::tests::price_delta_bounds_keep_full_width_before_comparison"],
      causes=(ExpectedFailure("price updates must compare full-width deltas before applying bounds",
          "crates/iroha_data_model/src/compute/mod.rs"),)),
    m("DM42", "compute sponsor bounds: saturate daily usage before comparison",
      ["compute::tests::sponsor_caps_keep_exact_daily_total_and_per_call_precedence"],
      causes=(ExpectedFailure("the full daily sum must retain per-call refusal precedence",
          "crates/iroha_data_model/src/compute/mod.rs"),)),
    m("DM43", "compute price bounds: saturate the percentage numerator to u64",
      ["compute::tests::price_delta_wide_numerator_rejects_extreme_reduction"],
      causes=(ExpectedFailure("price percentage must widen the numerator before multiplication",
          "crates/iroha_data_model/src/compute/mod.rs"),)),
    m("DM44", "completed FASTPQ tape: reset revives the terminal original destination",
      ["fastpq::execution_effect::admitted::tests::completed_tape_take_rejects_prepared_replay_without_reminting_custody"],
      causes=(ExpectedFailure("completed FASTPQ tape must refuse prepared replay without minting another graph",
          "crates/iroha_data_model/src/fastpq/execution_effect/admitted/tests.rs"),)),

]


# Daemon integration rules execute only in the owning daemon unit-test crate.
DAEMON_MUTATIONS = [
    m("DAMX101", "AMX relay advances past the earliest unresolved handoff",
      ["amx_relay::tests::earliest_unresolved_handoff_survives_later_custody_refusal"]),
    m("DAMX102", "AMX relay skips reauthentication of an earlier cold handoff",
      ["amx_relay::ledger::handoff_recovery_tests::cold_later_reservation_allows_read_only_reauthentication_of_prior_handoff"]),
    m("DAMX103", "AMX restart stops pending recovery at a refused fresh admission",
      ["amx_relay::admission::tests::restart_reaches_pending_original_beyond_refused_fresh_frontier"],
      causes=(ExpectedFailure("restart must service a restored carrier beyond the refused fresh frontier",
          "crates/irohad/src/amx_relay/admission.rs"),)),
    m("DAMX105", "AMX boundary wait: abandon the last read-only observation of a delayed acknowledgement",
      ["amx_relay::handoff_ack_tests::delayed_boundary_acknowledgements_use_the_original_visit_before_ordinary_work"],
      causes=(ExpectedFailure("a delayed acknowledgement must complete on its original boundary visit",
          "crates/irohad/src/amx_relay/handoff_ack_tests.rs"),)),
    m("DAMX104", "AMX restart retains an abandoned expiry scan after its exact reservation retired",
      ["amx_relay::expiry::tests::retired_expiry_cannot_pin_the_only_slot_after_restart"],
      causes=(ExpectedFailure("retired expiry must release its local scan for the first pending request",
          "crates/irohad/src/amx_relay/expiry.rs"),)),
    m("DAMX106", "AMX relay: Keep authority blocked until the local signed carrier finishes",
      ["amx_relay::ledger::handoff_recovery_tests::independent_handoff_advances_authority_without_retiring_absent_local_carrier"],
      causes=(ExpectedFailure("the authenticated handoff must unblock later ordinary delivery",
          "crates/irohad/src/amx_relay/handoff_recovery_tests.rs"),)),
    m("DAMX107", "AMX relay: Wait forever for an overreported destination height",
      ["amx_relay::ledger::handoff_recovery_tests::corrected_handoff_tip_resumes_at_verified_idle_prefix"],
      causes=(ExpectedFailure("a corrected idle tip must resume the ordinary workflow at the authenticated prefix",
          "crates/irohad/src/amx_relay/handoff_recovery_tests.rs"),)),
    m("DAMX108", "AMX relay: Spend every proof read on new destination heights",
      ["amx_relay::ledger::handoff_recovery_tests::one_read_growing_handoff_recovers_exact_rejected_carrier_across_restart"],
      causes=(ExpectedFailure("a growing handoff must give the exact signed carrier a proof turn",
          "crates/irohad/src/amx_relay/handoff_recovery_tests.rs"),)),
    m("DAMX109", "AMX relay: defer an ambiguous settlement lookup behind the entire source sweep",
      ["amx_relay::handoff_ack_tests::reopened_settlement_uses_unspent_visit_only_for_unchanged_ambiguous_dispatch"],
      causes=(ExpectedFailure("an unresolved settlement lookup must use the original remaining cadence",
          "crates/irohad/src/amx_relay/handoff_ack_tests.rs"),)),
    m("DAMX110", "AMX relay: spend uncertain dispatches on validated queue backpressure",
      ["amx_relay::ledger::retry_tests::validated_backpressure_preserves_signed_custody_and_prior_ambiguity_on_restart"],
      causes=(ExpectedFailure("validated backpressure must retain a never-admitted signed carrier",
          "crates/irohad/src/amx_relay/retry_tests.rs"),)),
    m("DAMX111", "AMX relay: replace a carrier at the last admissible millisecond",
      ["amx_relay::ledger::retry_tests::certified_expiry_requires_complete_history_strictly_after_signed_deadline"],
      causes=(ExpectedFailure("the signed carrier remains admissible at equality",
          "crates/irohad/src/amx_relay/retry_tests.rs"),)),
    m("DAMX112", "AMX relay: skip expiry recovery after definite non-admission",
      ["amx_relay::ledger::retry_tests::certified_expiry_after_backpressure_preserves_zero_admissions"],
      causes=(ExpectedFailure("an undispatched carrier must resume its certified exclusion walk",
          "crates/irohad/src/amx_relay/retry_tests.rs"),)),
    m("HC488", "AMX fresh admission: reset a refused finite admission round after every source sweep",
      ["amx_relay::admission::tests::completed_early_source_cannot_starve_later_pending_admission",
       "amx_relay::admission::tests::same_height_original_ordinals_receive_fair_admission"],
      causes=(ExpectedFailure("completed early source must not reacquire before the waiting later source",
          "crates/irohad/src/amx_relay/admission.rs"),
          ExpectedFailure("completed early source must not reacquire before the waiting later source",
          "crates/irohad/src/amx_relay/admission.rs"),)),
    m("HC489", "AMX signing: allow a journal reset to resign unresolved original signed custody",
      ["amx_relay::ledger::proof_tests::cold_journal_reset_cannot_resign_a_retained_unknown_or_applied_identity"],
      causes=(ExpectedFailure("original unresolved or applied custody must refuse a fresh signature after journal reset",
          "crates/irohad/src/amx_relay/ledger_tests.rs"),)),
    m("HC490", "AMX handoff custody: charge authority recovery against a full ordinary pool",
      ["amx_relay::pending_custody::tests::cold_full_ordinary_custody_preserves_capacity_for_one_exact_handoff_group"],
      causes=(ExpectedFailure("a full ordinary pool must not strand its prerequisite handoff: Capacity",
          "crates/irohad/src/amx_relay/pending_custody/tests.rs"),)),
    m("HC340", "AMX expiry recovery: treat decoded terminal journal state as fresh exact-carrier proof",
      ["amx_relay::ledger::expiry_recovery_tests::independently_decided_expiry_recovers_only_the_existing_exact_carrier_without_dispatch"],
      causes=(ExpectedFailure("read-only carrier recovery must preserve independently authenticated outcomes: unknown",
          "crates/irohad/src/amx_relay/expiry_recovery_tests.rs"),)),
    m("HC331", "AMX handoff recovery: omit independently applied original handoffs after epoch advancement",
      ["amx_relay::ledger::handoff_recovery_tests::fresh_relayer_recovers_independent_native_handoffs_after_two_epochs_and_restart"],
      causes=(ExpectedFailure("fresh relayer must recover the original independent successful handoff after its source epoch is no longer tracked",
          "crates/irohad/src/amx_relay/handoff_recovery_tests.rs"),)),
    m("HC332", "AMX source scan: continually move the frontier before retrying pending original handoffs",
      ["amx_relay::tests::growing_source_tip_cannot_starve_pending_original_handoff_retry"],
      causes=(ExpectedFailure("continuous source growth must not starve bounded retry of the original handoff",
          "crates/irohad/src/amx_relay.rs"),)),
    m("HC811", "AMX source scan: leave pending epoch-boundary handoffs behind the ordinary height scan",
      ["amx_relay::tests::restarted_route_visits_pending_epoch_boundaries_before_ordinary_heights"],
      causes=(ExpectedFailure("a restarted route must visit pending epoch boundaries before ordinary heights",
          "crates/irohad/src/amx_relay.rs"),)),
    m("HC866", "AMX cold scan: block the resident handoff behind its own occupied reservation",
      ["amx_relay::tests::cold_reserved_handoff_resumes_before_any_fresh_work"],
      causes=(ExpectedFailure("a cold resident handoff must resume through its own capacity refusal",
          "crates/irohad/src/amx_relay.rs"),)),
    m("HC867", "AMX recovery: let a pruned status override an authenticated carrier checkpoint",
      ["amx_relay::ledger::proof_tests::relay_recovers_exact_checkpoint_before_pruned_status_or_redispatch"],
      causes=(ExpectedFailure("pruned status must not override the authenticated carrier checkpoint",
          "crates/irohad/src/amx_relay/ledger_tests.rs"),)),
    m("HC868", "AMX recovery: walk past a certified carrier toward an inflated locator",
      ["amx_relay::ledger::proof_tests::relay_recovers_exact_checkpoint_before_pruned_status_or_redispatch"],
      causes=(ExpectedFailure("an inflated locator must not skip the original certified carrier",
          "crates/irohad/src/amx_relay/ledger_tests.rs"),)),
    m("HC880", "AMX recovery: retransmit on a pruned locator before inspecting the available prefix",
      ["amx_relay::ledger::proof_tests::pruned_locator_recovers_each_exact_carrier_before_retry_even_mid_walk"],
      causes=(ExpectedFailure("one read cannot authenticate H2 or permit redispatch",
          "crates/irohad/src/amx_relay/ledger_tests.rs"),)),
    m("HC881", "AMX dispatch: check consent before asynchronous transport preflight",
      ["amx_relay::ledger::approval_tests::prepare_rechecks_the_certified_grant_after_transport_preflight"],
      causes=(ExpectedFailure("a revoke during preflight must withhold the signed Prepare",
          "crates/irohad/src/amx_relay/approval_tests.rs"),)),
    m("HC882", "AMX admission: let a refused unsigned Prepare occupy the only settlement slot",
      ["amx_relay::ledger::approval_tests::unapproved_prepare_never_signs_or_dispatches_and_resumes_exact_signed_identity"],
      causes=(ExpectedFailure("an unsigned Prepare must not monopolize the only settlement slot",
          "crates/irohad/src/amx_relay/approval_tests.rs"),)),
    m("HC996", "AMX relay: count a declined SDK probe as a send",
      ["amx_relay::ledger::approval_tests::refused_transport_preflight_cannot_manufacture_an_ambiguous_send"],
      causes=(ExpectedFailure("a transport preflight refusal must return no dispatch future",
          "crates/irohad/src/amx_relay/approval_tests.rs"),)),
    m("HC897", "AMX recovery: ignore the applied tip when the original locator is unusable",
      ["amx_relay::ledger::proof_tests::stale_or_unavailable_locator_still_recovers_exact_final_tip"],
      causes=(ExpectedFailure("an unusable locator must not strand the original certified carrier",
          "crates/irohad/src/amx_relay/ledger_tests.rs"),)),
    m("HC266", "AMX relay journal identity substitutes an unrelated authenticated successful carrier",
      ["amx_relay::ledger::proof_tests::relay_journal_identity_cannot_substitute_an_unrelated_successful_carrier"]),
    m("HC105", "DKG generation restore: ignore original input marker or later producer intent",
      ["beacon_bootstrap::seat_attempt::durable_tests::input_marker_or_later_intent_cannot_restore_generation_or_grant_a_new_interval"]),
    m("HC106", "DKG generation restore: accept a replaced inherited input stream",
      ["beacon_bootstrap::seat_attempt::durable_tests::generation_reload_rejects_foreign_provider_original_cutoff_fake_h1_result_and_replaced_input"]),
    m("HC107", "DKG generation restore: replace original native expiry with a fresh caller interval",
      ["beacon_bootstrap::seat_attempt::durable_deadline::tests::actual_native_boot_origin_freeze_restore_cannot_extend_admitted_deadline"]),
    m("HC109", "DKG generation restore: treat visible complete files as already durable",
      ["beacon_bootstrap::seat_attempt::durable::tests::visible_complete_original_head_is_synced_before_restored_claim_and_publication"]),
    m("HC110", "DKG target proof: consume the once-verified original FIFO frame before durable preservation",
      ["beacon_bootstrap::seat_attempt::finality::tests::original_verified_target_proof_publication_refusal_retains_frame_and_never_advances_twice"]),
    m("HC111", "DKG later restore: ignore a surviving partial extraction or final-session intent",
      ["beacon_bootstrap::seat_attempt::later_restore_tests::complete_original_later_head_never_reopens_partial_next_read_or_extraction_intent"]),
    m("HC116", "DKG aggregate restore: omit original held-source file and directory durability barriers",
      ["beacon_bootstrap::seat_attempt::aggregate_tests::original_complete_aggregate_and_four_output_heads_restore_genuine_h3_h4_ancestry_same_claim_and_exact_private_bytes"]),
    m("HC117", "DKG aggregate export restore: treat a partial output set as an empty fresh destination",
      ["beacon_bootstrap::seat_attempt::aggregate_tests::original_aggregate_head_rejects_partial_final_output_prefix_before_private_export_adoption"]),
    m("HC119", "DKG native replay: pin a foreign charged proof source before checking its original pool",
      ["beacon_bootstrap::seat_attempt::finality::tests::durable_native_replay_rejects_foreign_source_pool_without_pinning_or_advancing"]),
    m("HC93", "broker beacon operation: reconstruct the authenticated session at every phase",
      ["runtime_provider_broker::protocol::platform::tests::beacon_operation_reuses_original_graph_across_ingress_dispatch_and_response"]),
    m("HC198", "DKG file publication: omit exact original creation mode initialization before public bytes",
      ["beacon_bootstrap::seat_export::tests::public_output_initializes_exact_original_creation_mode_before_publication_and_restore"]),
    m("HC200", "DKG aggregate restore: require adjacent live phase height while rebuilding complete original certified history",
      ["beacon_bootstrap::seat_attempt::finality::tests::aggregate_restart_replays_complete_original_history_before_next_phase_and_keeps_cutoff"]),
]


SDK_MUTATIONS = [
    m("SDK1", "Public Norito reads: accept missing or foreign response media",
      ["http::public::tests::public_norito_reads_refuse_missing_foreign_media_and_elapsed_requests",
       "http::public::tests::public_norito_reads_select_only_fixed_media_and_retain_original_public_policies"]),
]

PAYMENT_MUTATIONS = [
    m("SDK2", "AMX workflow: spend a dispatch on a refused retransmission preflight",
      ["workflow::engine_tests::preflight_refusal_preserves_earlier_ambiguous_dispatch"],
      causes=(ExpectedFailure("preflight refusal consumed a dispatch without a send",
          "crates/iroha_payment/src/workflow/engine_tests.rs"),)),
]

DEPLOY_MUTATIONS = [
    m("DEP1", "Managed AMX sources: reconstruct a lost published capsule over HTTP",
      ["bootstrap::amx_sources::tests::managed_amx_sources_refuse_partial_removed_and_substituted_custody_without_http_repair",
       "bootstrap::amx_sources::tests::managed_amx_sources_keep_original_g1_h2_across_advanced_checkpoint_and_reopen",
       "bootstrap::amx_sources::tests::managed_amx_sources_refuse_incomplete_staging_without_refetch_or_new_deadline"]),
    m("DEP2", "Managed AMX sources: accept same bytes from a replaced original file inode",
      ["bootstrap::amx_sources::tests::managed_amx_sources_bind_original_file_identity_and_exact_capsule_inventory",
       "bootstrap::amx_sources::tests::managed_amx_sources_feed_real_private_staging_and_exact_retained_generation"]),
    m("DEP3", "Managed AMX sources: omit the original deadline check after retained authentication",
      ["bootstrap::amx_sources::tests::managed_amx_sources_recheck_deadline_after_retained_authentication_without_refetch"]),
    m("DEP4", "Managed AMX sources: publish a new capsule after original acquisition expires",
      ["bootstrap::amx_sources::tests::managed_amx_sources_refuse_wrong_parent_height_and_expired_reads_before_publication"]),
    m("DEP5", "Managed AMX sources: reopen replaced G1/H2 from an unchanged local record",
      ["bootstrap::amx_sources::tests::managed_amx_sources_reopen_refuses_identical_g1_h2_replacement_without_http_repair",
       "bootstrap::amx_sources::tests::managed_amx_sources_reopen_preserves_original_native_pair_and_directory_without_new_reads"]),
    m("DEP6", "Administrative AMX registration: accept a substituted original child or signer",
      ["attachment::amx_registration::tests::original_amx_administrator_child_fees_time_and_checkpoint_survive_reopen_and_refuse_substitution"]),
    m("DEP7", "signed service profile: reconstruct completed original authenticated genesis metadata",
      ["sora_network::private_root::tests::private_root_preparation_executes_signed_genesis_and_retains_owner_on_reopen"]),

]


def index_mutations(mutations):
    """Reject duplicate ids before selecting a test or counting a mutation kill."""
    indexed = {}
    for mutation in mutations:
        if mutation.id in indexed:
            raise ValueError(f"duplicate mutation id {mutation.id}")
        indexed[mutation.id] = mutation
    return indexed


BY_ID = index_mutations(MUTATIONS)



TORII_MUTATIONS = [
    m("TOR1", "Pipeline cache: accept a block outcome without its exact canonical transaction binding",
      ["tests_runtime_handlers::pipeline_status_cached_applied_refuses_removed_original_membership",
       "tests_runtime_handlers::prepared_submit_outcome_cached_applied_refuses_removed_original_membership"]),
    m("TOR2", "Pipeline pending refresh: use execution capacity before original query admission and mutate the cache on refusal",
      ["tests_runtime_handlers::pipeline_status_pending_refresh_retains_original_query_refusal_and_pending_source"]),
    m("TOR3", "Finite finality HTTP stop control: retire original query credit before an unpolled worker error or deadline result",
      ["finality_interval::tests::failed_and_timed_out_workers_keep_original_credit_until_unpolled_stop_control_retires"]),
    m("TOR4", "Push replay: discard the original current carrier attempt on a late capacity refusal",
      ["push::tests::push_replay_late_capacity_retains_original_frame_and_waits_for_external_release",
       "push::tests::push_replay_verification_slot_capacity_preserves_original_wait_and_resumes"]),
    m("TOR5", "Push startup: read genesis execution before its genuine committed successor instead of waiting",
      ["push::tests::push_worker_genesis_bootstrap_waits_for_authenticated_successor_and_shutdown",
       "push::tests::push_worker_genesis_bootstrap_rejects_corrupt_history_and_nonzero_cursor"]),
    m("TOR6", "Push replay discards its authenticated prefix on a cooperative yield",
      ["push::tests::push_replay_restarts_beyond_page_and_cumulative_byte_limits"],
      causes=(ExpectedFailure("retain the same authenticated prefix between replay steps",
          "crates/iroha_torii/src/push.rs"),)),
    m("TOR7", "Push replay discards the authenticated carrier when its delivery queue is full",
      ["push::tests::paid_recovery::paid_push_keeps_the_original_across_queue_drain_and_cursor_loss"],
      causes=(ExpectedFailure("a drained push queue must reuse its authenticated paid carrier",
          "crates/iroha_torii/src/push/tests/paid_recovery.rs"),)),

]


NORITO_MUTATIONS = [
    m("NC1", "Direct canonical JSON: omit original active-counter family capture",
      ["core::decode_attempt::tests::direct_json_refusal_keeps_original_context_and_retry"]),
    m("NC2", "Decode provenance: accept a saved refusal without its observer root and boundary",
      ["core::decode_attempt::tests::direct_attempt_replay_under_same_counter_owner_is_invalid",
       "core::decode_attempt::tests::direct_attempt_cross_thread_replay_with_original_shared_context_is_invalid",
       "core::decode_attempt::tests::direct_nested_attempts_preserve_parent_origin_and_refuse_old_sibling",
       "core::decode_attempt::tests::already_active_direct_attempt_rejects_later_foreign_thread_root"]),
    m("NC3", "Decode provenance: wrap an exhausted observer identity sequence",
      ["core::decode_attempt::tests::observer_boundary_sequence_exhaustion_never_wraps"]),
    m("NC4", "JSON resource conversion: discard original unscoped decoder fields",
      ["json::tests::core_resource_errors_roundtrip_exact_fields_without_fresh_scope",
       "json::tests::direct_json_parser_retains_unscoped_fields_and_same_input_retry"]),
    m("NC5", "JSON resource conversion: turn malformed input into allocator refusal",
      ["json::tests::non_resource_core_errors_cannot_become_json_allocator_refusals"]),
    m("NC6", "JSON depth: omit original active relative structural depth admission",
      ["json::decode_depth_tests::typed_and_fast_documents_preserve_exact_and_short_active_depth",
       "json::decode_depth_tests::borrowed_and_skipped_values_check_the_peak_before_advancing_the_cursor",
       "json::value_depth_tests::native_value_and_aggregate_conversions_enforce_exact_and_short_depth"]),
    m("NC7", "Fast JSON entry: construct the structural tape before original depth refusal",
      ["json_parse_string_allocations::fast_depth_order::active_depth_refuses_before_structural_tape_allocation",
       "json_parse_string_allocations::fast_depth_order::fixed_depth_refuses_before_structural_tape_allocation"],
      causes=(ExpectedFailure("active depth refusal must precede structural tape allocation",
          "crates/norito/src/../tests/json_parse_string_allocations.rs"),
          ExpectedFailure("fixed depth refusal must precede structural tape allocation",
          "crates/norito/src/../tests/json_parse_string_allocations.rs"))),
    m("NC8", "Native JSON Value: restore uncharged clone of original owners",
      ["json_from_value_fast::resource_budget::native_value_clone_charges_strings_arrays_and_object_owners"]),
    m("NC9", "Native JSON Vec<T>: omit original sequence admission",
      ["json_from_value_fast::resource_budget::vec_conversion_enforces_sequence_total_and_storage_budgets"]),
    m("NC10", "Native JSON std::collections::BTreeSet<T>: omit original sequence admission",
      ["json_from_value_fast::resource_budget::btree_set_conversion_enforces_sequence_total_and_storage_budgets"]),
    m("NC11", "Native JSON std::collections::HashSet<T>: omit original sequence admission",
      ["json_from_value_fast::resource_budget::hash_set_conversion_enforces_sequence_total_and_storage_budgets"]),
    m("NC12", "Native JSON std::collections::BTreeMap<K, V>: omit original sequence admission",
      ["json_from_value_fast::resource_budget::btree_map_conversion_enforces_sequence_total_and_storage_budgets"]),
    m("NC13", "Native JSON std::collections::HashMap<K, V>: omit original sequence admission",
      ["json_from_value_fast::resource_budget::hash_map_conversion_enforces_sequence_total_and_storage_budgets"]),
    m("NC14", "Decoded JSON fields: omit original UTF-8 byte admission",
      ["json_parse_string_allocations::field_budget::owned_strings_check_decoded_field_before_allocation",
       "json_parse_string_allocations::field_budget::parser_reference_fields_refuse_before_escape_scratch",
       "json_parse_string_allocations::field_budget::tape_reference_fields_refuse_before_escape_scratch",
       "json_parse_string_allocations::field_budget::native_string_copies_and_hex_fields_use_decoded_utf8_length",
       "json_parse_string_allocations::field_budget::borrowed_and_buffered_keys_preserve_field_admission_and_colon_progress",
       "json_parse_string_allocations::field_budget::key_hash_fields_preserve_hash_last_key_and_tape_cursor",
       "json_parse_string_allocations::field_budget::direct_numeric_map_keys_cannot_bypass_field_limit",
       "json_parse_string_allocations::field_budget::field_refusal_preserves_scope_identity_retry_and_cumulative_charge"]),
    m("NC15", "Owned JSON cleanup: replace iterative ownership release with recursive drop",
      ["json_cleanup_stack_tests::array_comb_cleanup_survives_default_stack_child",
       "json_cleanup_stack_tests::object_comb_cleanup_survives_default_stack_child"],
      causes=(ExpectedFailure("original JSON cleanup must not overflow the default-stack child",
          "crates/norito/src/json_cleanup_stack_tests.rs"),
          ExpectedFailure("original JSON cleanup must not overflow the default-stack child",
          "crates/norito/src/json_cleanup_stack_tests.rs"))),
    m("NC16", "Nested decode: return an input-derived limit without its own retired observer",
      ["core::decode_attempt::tests::nested_input_limit_is_never_adopted_by_a_coincident_caller_ceiling"]),

]


P2P_MUTATIONS = [
    m("NET1", "Receive-credit constructor: release the original source before rejected I/O closes",
      ["peer::receive_credit::stream::constructor_tests::constructor_peer_mismatch_closes_io_before_source_reuse",
       "peer::receive_credit::stream::constructor_tests::constructor_writer_refusal_closes_io_before_source_reuse"],
      causes=(ExpectedFailure("source cannot be rebound while either I/O half remains alive",
                  "crates/iroha_p2p/src/peer/receive_credit/stream.rs"),) * 2),
    m("HC840", "Signed hello: accept a peer with a different execution-policy digest",
      ["peer::tests::signed_peer_policy_mismatch_stops_before_ready"],
      causes=(ExpectedFailure("different signed execution policy reached Ready",
                  "crates/iroha_p2p/src/peer_tests.rs"),)),
]


def package_options(args):
    """Select the actual implementation owner without propagating a mutation to dependencies."""
    if getattr(args, "p2p", False):
        return "iroha_p2p", "mutation-testing", "SUMERAGI_P2P_MUTATION"
    if getattr(args, "norito", False):
        return "norito", "mutation-testing", "SUMERAGI_NORITO_MUTATION"
    if getattr(args, "torii", False):
        return "iroha_torii", "mutation-testing", "SUMERAGI_TORII_MUTATION"
    if getattr(args, "sdk", False):
        return "iroha", "mutation-testing", "SUMERAGI_SDK_MUTATION"
    if getattr(args, "payment", False):
        return "iroha_payment", "mutation-testing", "SUMERAGI_SDK_MUTATION"
    if getattr(args, "deploy", False):
        return "iroha_deploy", "mutation-testing", "SUMERAGI_DEPLOY_MUTATION"
    if getattr(args, "model", False):
        return "iroha_data_model", "mutation-testing", "SUMERAGI_MODEL_MUTATION"
    if getattr(args, "daemon", False):
        return "irohad_lib", "mutation-testing", "SUMERAGI_DAEMON_MUTATION"
    if getattr(args, "core", False):
        return "iroha_core", "mutation-testing,iroha-core-tests", "SUMERAGI_CORE_MUTATION"
    return CRATE, FEATURES, "SUMERAGI_MUTATION"

TEST_COMPLETION = re.compile(
    r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"(\d+) measured; (\d+) filtered out; finished in \d+(?:\.\d+)?s$", re.M)
TEST_RUNNING = re.compile(r"^running (\d+) tests?$", re.M)
TEST_LIST = re.compile(r"^(\S+): test$", re.M)
TEST_LIST_COMPLETION = re.compile(r"^(\d+) tests?, (\d+) benchmarks?$", re.M)


def serial_test_terminals(output):
    """Bind each inline or logger-split status to its one serial libtest owner.

    The caller also checks discovery, process exit, counts and header/summary
    order. An orphan, duplicate or unfinished terminal never qualifies a result.
    """
    results = []
    pending = None
    valid = True
    offset = 0
    for line in output.splitlines(keepends=True):
        text = line.rstrip("\r\n")
        start = re.fullmatch(r"test (\S+)(?: - should panic)? \.\.\.(?: (.*))?", text)
        if start:
            if pending is not None:
                valid = False
            pending = (start.group(1), offset)
            status = start.group(2) or ""
        else:
            status = text
        if re.fullmatch(r"ok|FAILED|ignored(?:, .*?)?", status):
            if pending is None:
                valid = False
            else:
                name, begin = pending
                results.append((name, status, begin, offset + len(text)))
                pending = None
        if text.startswith("test result:") and pending is not None:
            valid = False
        offset += len(line)
    return results, valid and pending is None


PANIC_HEADER = re.compile(r"^thread '[^']+'(?: \(\d+\))? panicked at [^\n]+:\n", re.M)
PANIC = re.compile(r"^thread '([^']+)'(?: \(\d+\))? panicked at (.+):[0-9]+:[0-9]+:\n([^\n]*)", re.M)
ISOLATED_HARNESS_SOURCE = "crates/iroha_core/src/unit_test_support.rs"


def listed_panics(text):
    """List each panic, and whether every panic header had the complete form."""
    panics = [dict(thread=panic.group(1), source=panic.group(2), message=panic.group(3))
              for panic in PANIC.finditer(text)]
    return panics, len(panics) == len(PANIC_HEADER.findall(text))


def isolated_child_panics(name, panics, body):
    """Read the assertion of a test that `run_in_isolated_harness` ran in its own process.

    The parent only relays the child's exit and quotes both child streams, each line behind
    `  | `. Unless they show this one test failing alone, the parent's own panic stays.
    """
    relay = dict(thread=name, source=ISOLATED_HARNESS_SOURCE,
                 message=f"{name} failed in its isolated harness")
    if panics != [relay]:
        return None
    report = re.search(
        r"^" + re.escape(relay["message"]) + r"\nstdout:\n((?:  \| [^\n]*\n)*)\nstderr:\n((?:  \| [^\n]*\n)*)",
        body, re.M)
    if report is None:
        return None
    stdout, stderr = (re.sub(r"^  \| ", "", quoted, flags=re.M) for quoted in report.groups())
    terminals, terminals_valid = serial_test_terminals(stdout)
    completions = [found[:5] for found in TEST_COMPLETION.findall(stdout)]
    if (not terminals_valid or [found[:2] for found in terminals] != [(name, "FAILED")]
            or TEST_RUNNING.findall(stdout) != ["1"] or completions != [("FAILED", "0", "1", "0", "0")]):
        return None
    child, complete = listed_panics(stderr)
    return child if child and complete else None


def captured_test_panics(output):
    """Keep each panic inside its exact libtest captured-output owner."""
    headers = list(re.finditer(r"^---- (\S+) stdout ----$", output, re.M))
    boundaries = list(re.finditer(r"^(?:---- \S+ stdout ----|failures:|test result:.*)$", output, re.M))
    result = {}
    accounted = 0
    valid = True
    for header in headers:
        name = header.group(1)
        end = next((boundary.start() for boundary in boundaries if boundary.start() > header.start()), len(output))
        body = output[header.end():end]
        panics, complete = listed_panics(body)
        valid = valid and name not in result and complete
        accounted += len(panics)
        result[name] = isolated_child_panics(name, panics, body) or panics
    return result, valid and accounted == len(PANIC_HEADER.findall(output))


def expected_test_failure(name, expected, panics):
    """An incidental message or fixture failure cannot kill a declared causal control."""
    if not panics or len(panics) != (2 if expected.worker_thread else 1):
        return False
    first = panics[0]
    if (first['thread'] != (expected.worker_thread or name) or first['source'] != expected.source
            or first['message'] not in (expected.cause,
                f"assertion `left == right` failed: {expected.cause}",
                f"assertion `left != right` failed: {expected.cause}")):
        return False
    return not expected.worker_thread or panics[1] == {
        'thread': name, 'source': expected.join_source, 'message': expected.join_message}


@dataclass
class Step:
    status: str  # pass | fail | build-error | execution-error | timeout | missing-test | skipped
    seconds: float = 0.0
    failed: list = field(default_factory=list)
    ran: list = field(default_factory=list)
    detail: list = field(default_factory=list)
    log: str = ""
    selected: list = field(default_factory=list)
    discovery_log: str = ""
    panics: dict = field(default_factory=dict)
    panic_owners_valid: bool = False
    artifact: dict | None = None
    custody: dict = field(default_factory=dict)
    seed_results: dict | None = None


def captured_seed_counts(output):
    """Associate each aggregate with its libtest stdout owner, including failed sweeps."""
    counts = {}
    owner = None
    for line in output.splitlines():
        if header := re.fullmatch(r"---- (\S+) stdout ----", line):
            owner = header[1]
        elif line in ("successes:", "failures:") or line.startswith("test result:"):
            owner = None
        elif count := re.match(r"(F\d+[\w+]*|exact-quorum): (\d+) seeds passed, (\d+) failed\b", line):
            counts.setdefault(count[1], []).append((owner, int(count[2]), int(count[3])))
    return counts


def account_scenario_seeds(step, output, name, seeds, start, end):
    """Only a complete owned observation can establish a successful scenario sweep."""
    counts = captured_seed_counts(output)
    if step.status == "fail" and not counts:
        # An assertion in the World can stop a mutant before the ordered fold finishes.
        step.detail.append("scenario failed before reporting seed totals")
        return
    label = next((key for key, test in SWEEPS.items() if test == name), None)
    body = output[start:end]
    section = "failures:" if name in step.failed else "successes:"
    parts = body.split("\n" + section + "\n")
    if (len(parts) != 3 or parts[1].count(f"---- {name} stdout ----") != 1
            or name not in parts[2].split() or set(counts) != {label}
            or len(counts[label]) != 1 or captured_seed_counts(parts[1]) != counts):
        step.status = "execution-error"
        step.detail.append(f"missing, duplicate or misplaced scenario counts for {name}")
        return
    owner, passed, failed = counts[label][0]
    step.seed_results = {"passed": passed, "failed": failed}
    if owner != name or passed + failed != seeds or (failed and name not in step.failed):
        step.status = "execution-error"
        step.detail.append(f"{name} requires {seeds} seeds, observed {counts[label]}")
    elif failed:
        first = re.findall(rf"^{re.escape(label)}: {failed} failing seeds; first \(seed (\d+)\):$",
                           parts[1], re.M)
        if len(first) != 1 or int(first[0]) >= seeds:
            step.status = "execution-error"
            step.detail.append(f"missing or invalid first failing seed for {name}")
        else:
            step.seed_results["first_failed"] = int(first[0])


def executable_identity(path, target_dir):
    """Hash the actual emitted regular executable without following path aliases."""
    path, target_dir = Path(path), Path(target_dir)
    if (not path.is_absolute() or path.resolve(strict=True) != path
            or target_dir.resolve(strict=True) != target_dir
            or target_dir not in path.parents):
        raise ValueError("executable is outside the original canonical target directory")

    def identity(value):
        return {"device": value.st_dev, "inode": value.st_ino, "size": value.st_size,
                "mtime_ns": value.st_mtime_ns, "ctime_ns": value.st_ctime_ns,
                "mode": value.st_mode, "links": value.st_nlink}

    named = path.lstat()
    if not stat.S_ISREG(named.st_mode) or not named.st_size or not os.access(path, os.X_OK):
        raise ValueError("emitted executable is not a nonempty executable regular file")
    descriptor = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
    with os.fdopen(descriptor, "rb") as source:
        opened = identity(os.fstat(source.fileno()))
        if opened != identity(named):
            raise ValueError("executable changed while opening the original")
        digest = hashlib.sha256()
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
        if opened != identity(os.fstat(source.fileno())) or opened != identity(path.lstat()):
            raise ValueError("executable changed while hashing the original")
    return {"path": str(path), "sha256": digest.hexdigest(), **opened}


def cargo_observation(raw, args, target_dir, mutation):
    """Separate only Cargo's pre-harness envelopes and bind its one owning libtest."""
    native, records, finished = [], [], []
    reasons = {"compiler-artifact", "compiler-message", "build-script-executed", "build-finished"}
    for line in raw.splitlines(keepends=True):
        record = None
        if not finished and line.startswith("{"):
            try:
                candidate = json.loads(line)
            except ValueError:
                candidate = None
            if isinstance(candidate, dict) and candidate.get("reason") in reasons:
                record = candidate
        if record is None:
            native.append(line)
        else:
            records.append(record)
            if record["reason"] == "build-finished":
                finished.append(record)
    observation = {"artifact": None, "errors": [], "compiler_errors": [
        record.get("message", {}).get("rendered", "") for record in records
        if record["reason"] == "compiler-message"
        and isinstance(record.get("message"), dict)
        and record["message"].get("level") == "error"]}
    try:
        if len(finished) != 1 or finished[0].get("success") is not True:
            raise ValueError("Cargo did not emit one successful build-finished record")
        emitted = [record for record in records if record["reason"] == "compiler-artifact"
                   and record.get("executable") is not None]
        if len(emitted) != 1:
            raise ValueError("Cargo did not emit exactly one executable artifact")
        record = emitted[0]
        crate, features, _ = package_options(args)
        directory = "irohad" if crate == "irohad_lib" else crate
        owner = REPO / "crates" / directory
        target = record.get("target")
        profile = record.get("profile")
        if not isinstance(target, dict) or not isinstance(profile, dict):
            raise ValueError("Cargo executable target/profile metadata is malformed")
        expected_name = "irohad" if crate == "irohad_lib" else crate
        if (record.get("manifest_path") != str(owner / "Cargo.toml")
                or not isinstance(record.get("package_id"), str)
                or not record["package_id"].startswith("path+" + owner.as_uri() + "#")
                or target.get("kind") != ["lib"] or target.get("crate_types") != ["lib"]
                or target.get("name") != expected_name
                or target.get("src_path") != str(owner / "src/lib.rs")
                or target.get("test") is not True or profile.get("test") is not True
                or not isinstance(record.get("features"), list)
                or not all(isinstance(value, str) for value in record["features"])
                or len(set(record["features"])) != len(record["features"])
                or not set(features.split(",")).issubset(record["features"])
                or not isinstance(record.get("filenames"), list)
                or record["executable"] not in record["filenames"]):
            raise ValueError("Cargo executable does not belong to the exact owning libtest")
        artifact = {key: record[key] for key in
                    ("package_id", "manifest_path", "target", "profile", "features", "executable")}
        artifact["mutation"] = mutation
        artifact["identity"] = executable_identity(record["executable"], target_dir)
        observation["artifact"] = artifact
    except (OSError, ValueError, TypeError) as error:
        observation["errors"].append(str(error))
    return "".join(native), observation


# Only Cargo's public runtime metadata and loader paths may enter retained receipts.
# Owner build scripts currently emit no rustc-env fields. Add an explicit reviewed
# field here if an owner introduces one; never capture the whole parent environment.
CARGO_RUNTIME_FIELDS = (
    "CARGO", "CARGO_MANIFEST_DIR", "CARGO_MANIFEST_PATH", "CARGO_PKG_NAME",
    "CARGO_PKG_VERSION", "CARGO_PKG_VERSION_MAJOR", "CARGO_PKG_VERSION_MINOR",
    "CARGO_PKG_VERSION_PATCH", "CARGO_PKG_VERSION_PRE", "CARGO_PKG_AUTHORS",
    "CARGO_PKG_DESCRIPTION", "CARGO_PKG_HOMEPAGE", "CARGO_PKG_REPOSITORY",
    "CARGO_PKG_LICENSE", "CARGO_PKG_LICENSE_FILE", "CARGO_PKG_RUST_VERSION",
    "CARGO_PKG_README", "OUT_DIR", "PATH", "LD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH", "DYLD_LIBRARY_PATH", "LIBPATH",
)


def capture_runtime(arguments):
    """Cargo target runner: retain its runtime context without executing the harness."""
    if len(arguments) != 3:
        raise ValueError("runtime capture requires one output, owner and executable")
    output, owner, executable = map(Path, arguments)
    if (not output.is_absolute() or not owner.is_absolute()
            or not executable.is_absolute() or Path.cwd() != owner
            or os.environ.get("CARGO_MANIFEST_DIR") != str(owner)
            or os.environ.get("CARGO_MANIFEST_PATH") != str(owner / "Cargo.toml")):
        raise ValueError("runtime capture does not belong to the owning package")
    if "RUST_MIN_STACK" in os.environ:
        raise ValueError("mutation qualification requires the default native stack")
    runtime = {"argv": [str(executable)], "cwd": str(owner), "environment": {
        key: os.environ.get(key) for key in CARGO_RUNTIME_FIELDS}}
    # A second runner invocation cannot overwrite the first and then claim success.
    with output.open("x", encoding="utf-8") as destination:
        json.dump(runtime, destination, ensure_ascii=True, sort_keys=True)
        destination.write("\n")
    return 0


def artifact_digest(artifact):
    """Bind retained Cargo metadata and captured context to the original executable."""
    payload = {key: value for key, value in artifact.items() if key != "binding_sha256"}
    return hashlib.sha256(json.dumps(payload, sort_keys=True, separators=(",", ":"),
                                     ensure_ascii=True).encode("utf-8")).hexdigest()


def runtime_loader_key():
    """Name the loader field Cargo supplies on the current native platform."""
    if os.name == "nt":
        return "PATH"
    if sys.platform == "darwin":
        return "DYLD_FALLBACK_LIBRARY_PATH"
    return "LIBPATH" if sys.platform.startswith("aix") else "LD_LIBRARY_PATH"


def validate_runtime(artifact):
    """Require the sole captured invocation of the exact Cargo-owned package."""
    runtime = artifact["runtime"]
    owner = str(Path(artifact["manifest_path"]).parent)
    environment = runtime.get("environment")
    if (set(runtime) != {"argv", "cwd", "environment"}
            or runtime["argv"] != [artifact["executable"]] or runtime["cwd"] != owner
            or not isinstance(environment, dict)
            or set(environment) != set(CARGO_RUNTIME_FIELDS)
            or any(value is not None and not isinstance(value, str)
                   for value in environment.values())
            or environment["CARGO_MANIFEST_DIR"] != owner
            or environment["CARGO_MANIFEST_PATH"] != artifact["manifest_path"]
            or not environment["CARGO"]
            or not environment[runtime_loader_key()]
            or environment["CARGO_PKG_NAME"] != (
                "irohad_lib" if Path(owner).name == "irohad" else Path(owner).name)):
        raise ValueError("captured runtime does not match the original owning executable")
    return runtime


def cargo_build_options(args):
    """Keep the same owning package, feature set and named profile in every phase."""
    crate, features, _ = package_options(args)
    profile = ("test" if any(getattr(args, owner, False) for owner in
                           ("model", "sdk", "payment", "deploy", "torii", "norito", "p2p")) else
               (getattr(args, "core_profile", None) or "test") if getattr(args, "core", False) else None)
    profile_options = ["--profile", profile] if profile else ["--release"]
    return ["cargo", "test", "--locked", "-p", crate, *profile_options,
            "--features", features, "--lib", "--message-format=json-render-diagnostics"]


def capture_build_command(args, env, log_path, started, timeout):
    """Select the native compiler host and one capture-only Cargo target runner."""
    compiler = env.get("RUSTC") or env.get("CARGO_BUILD_RUSTC") or "rustc"
    probe_command = [compiler, "-vV"]
    remaining = max(0.0, timeout - (time.monotonic() - started)) if timeout else None
    if remaining == 0:
        raise ValueError("native host preparation exhausted the original build deadline")
    probe = subprocess.Popen(probe_command, cwd=REPO, env=env, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, start_new_session=True)
    expired = False
    try:
        raw, _ = probe.communicate(timeout=remaining)
    except subprocess.TimeoutExpired:
        raw, _ = probe.communicate()
        expired = True
    probe_path = log_path.with_suffix(".compiler.log")
    probe_path.write_bytes(raw)
    hosts = re.findall(r"^host: ([A-Za-z0-9_-]+)$", raw.decode("utf-8"), re.MULTILINE)
    if expired or probe.returncode != 0 or len(hosts) != 1:
        raise ValueError("selected compiler did not identify one native host within the build deadline")
    host = hosts[0]
    crate, _, _ = package_options(args)
    owner = REPO / "crates" / ("irohad" if crate == "irohad_lib" else crate)
    capture_path = log_path.with_suffix(".runtime.json")
    if capture_path.exists() or capture_path.is_symlink():
        raise ValueError("runtime capture output already exists")
    runner = [str(Path(sys.executable).resolve()), "-I", str(Path(__file__).resolve()),
              "--capture-runtime", str(capture_path), str(owner)]
    # Cargo accepts a runner string as whitespace-separated arguments. A scalar
    # CLI value replaces ambient runners instead of concatenating array arguments.
    if any(not argument or any(character.isspace() for character in argument) for argument in runner):
        raise ValueError("capture runner paths must not contain whitespace")
    # An explicit native target prevents an ambient cross target or runner from
    # executing a test during capture. Host/target units are intentionally separate.
    # Pin the compiler we queried instead of consulting a different build.rustc.
    env["RUSTC"] = compiler
    cmd = [*cargo_build_options(args),
           "--target", host, "--config", "build.rustc=" + json.dumps(compiler),
           "--config", "target." + host + ".runner=" + json.dumps(" ".join(runner))]
    preparation = {"compiler_command": probe_command, "compiler_log": str(probe_path),
                   "compiler_log_sha256": hashlib.sha256(raw).hexdigest(),
                   "native_host": host, "capture_path": str(capture_path),
                   "runner": runner, "explicit_native_target": True}
    return cmd, preparation


def cargo_test(args, target_dir, mutation, filters, seeds, timeout, log_path, no_run=False,
               expected_artifact=None):
    """Build once with Cargo capture; launch only that original libtest thereafter."""
    env = dict(os.environ)
    for key in ("SUMERAGI_MUTATION", "SUMERAGI_CORE_MUTATION", "SUMERAGI_DAEMON_MUTATION",
                "SUMERAGI_MODEL_MUTATION", "SUMERAGI_SDK_MUTATION", "SUMERAGI_DEPLOY_MUTATION",
                "SUMERAGI_TORII_MUTATION", "SUMERAGI_NORITO_MUTATION", "SUMERAGI_P2P_MUTATION",
                "SUMERAGI_SIM_SEED", "SUMERAGI_SIM_SEED_BASE", "SUMERAGI_SIM_SEEDS",
                "RUST_TEST_NOCAPTURE", "NORITO_JSON_CLEANUP_TEST_CHILD"):
        env.pop(key, None)
    _, _, mutation_env = package_options(args)
    if mutation:
        env[mutation_env] = mutation
    if seeds is not None:
        env["SUMERAGI_SIM_SEEDS"] = str(seeds)
    env["CARGO_TARGET_DIR"] = str(target_dir)
    started = time.monotonic()
    before, errors, raw, code, launched = None, [], b"", None, False
    cmd, cwd, preparation = [], REPO, None
    log_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        if "RUST_MIN_STACK" in env:
            raise ValueError("mutation qualification requires the default native stack")
        if no_run:
            cmd, preparation = capture_build_command(args, env, log_path, started, timeout)
        else:
            if expected_artifact is None or expected_artifact.get("mutation") != mutation:
                raise ValueError("native invocation lacks its original same-mutation build artifact")
            before = executable_identity(expected_artifact["executable"], target_dir)
            if before != expected_artifact["identity"]:
                raise ValueError("original executable changed before native invocation")
            if expected_artifact.get("binding_sha256") != artifact_digest(expected_artifact):
                raise ValueError("original Cargo metadata or captured runtime changed before native invocation")
            if expected_artifact["build_options"] != cargo_build_options(args):
                raise ValueError("native invocation changed its original build owner/profile/features")
            runtime = validate_runtime(expected_artifact)
            for key, value in runtime["environment"].items():
                if value is None:
                    env.pop(key, None)
                else:
                    env[key] = value
            cwd = Path(runtime["cwd"])
            cmd = [expected_artifact["executable"], *filters]
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        errors.append(str(error))
    remaining = max(0.0, timeout - (time.monotonic() - started)) if timeout else None
    if not errors and remaining != 0:
        try:
            proc = subprocess.Popen(cmd, cwd=cwd, env=env, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, start_new_session=True)
            launched = True
            try:
                raw, _ = proc.communicate(timeout=remaining)
                code = proc.returncode
            except subprocess.TimeoutExpired:
                raw, _ = proc.communicate()
                code = None
        except OSError as error:
            errors.append(str(error))
    elif remaining == 0:
        errors.append("preparation exhausted the original phase deadline")
    log_path.write_bytes(raw)
    receipt = {"artifact": None, "errors": [], "compiler_errors": []}
    try:
        out = raw.decode("utf-8")
        if no_run:
            out, receipt = cargo_observation(out, args, target_dir, mutation)
            if receipt["artifact"] is not None:
                if code != 0 or preparation is None or receipt["compiler_errors"]:
                    raise ValueError("Cargo capture build did not complete successfully")
                capture_raw = Path(preparation["capture_path"]).read_bytes()
                preparation["capture_sha256"] = hashlib.sha256(capture_raw).hexdigest()
                runtime = json.loads(capture_raw.decode("utf-8"))
                artifact = receipt["artifact"]
                artifact["runtime"] = runtime
                artifact["build_options"] = cargo_build_options(args)
                validate_runtime(artifact)
                artifact["binding_sha256"] = artifact_digest(artifact)
        elif launched:
            # Native stdout is native data, including JSON that resembles Cargo.
            receipt["artifact"] = expected_artifact
    except (OSError, UnicodeDecodeError, ValueError, KeyError, TypeError, AttributeError) as error:
        if isinstance(error, UnicodeDecodeError):
            out = ""
        receipt["errors"].append(str(error))
        receipt["artifact"] = None
    receipt["errors"][:0] = errors
    receipt["before"] = before
    if expected_artifact is not None:
        try:
            receipt["after"] = executable_identity(expected_artifact["executable"], target_dir)
            if receipt["after"] != before:
                receipt["errors"].append("original executable changed during native invocation")
        except (OSError, ValueError, KeyError, TypeError) as error:
            receipt["errors"].append(str(error))
    elapsed = time.monotonic() - started
    if timeout and elapsed > timeout:
        code = None
    receipt.update(command=cmd, cwd=str(cwd), mutation=mutation, seeds=seeds,
                   target_dir=str(target_dir), preparation=preparation,
                   original_deadline_seconds=timeout, deadline_exceeded=bool(timeout and elapsed >= timeout),
                   exit_code=code, seconds=elapsed, launched=launched,
                   raw_log=str(log_path), raw_log_sha256=hashlib.sha256(raw).hexdigest())
    receipt_path = log_path.with_suffix(".artifact.json")
    receipt["receipt"] = str(receipt_path)
    receipt_path.write_text(json.dumps(receipt, indent=2) + "\n")
    return code, out, elapsed, receipt

def test_selector_matches(selector, name):
    """Resolve a full test path or every exact leaf, without a substring substitute."""
    return name == selector if "::" in selector else name.rsplit("::", 1)[-1] == selector


def required_test_failures(filters, failed):
    """Retain only failures of declared controls, separately from selected extras."""
    return sorted(name for name in failed
                  if any(test_selector_matches(selector, name) for selector in filters))


def run_step(args, target_dir, mutation, filters, seeds, timeout, log_path, artifact=None):
    """Account for the actual substring selection within one original deadline."""
    started = time.monotonic()
    discovery_log = log_path.with_name(log_path.stem + ".discovery" + log_path.suffix)
    discovery_code, listing, discovery_elapsed, discovery_custody = cargo_test(
        args, target_dir, mutation, [*filters, "--list", "--format", "pretty", "--color", "never"],
        seeds, timeout, discovery_log, expected_artifact=artifact)
    selected = TEST_LIST.findall(listing)
    declared = TEST_LIST_COMPLETION.findall(listing)
    elapsed = max(time.monotonic() - started, discovery_elapsed)
    step = Step(status="pass", seconds=round(elapsed, 1), selected=selected,
                log=str(log_path), discovery_log=str(discovery_log), artifact=artifact,
                custody={"discovery": discovery_custody})
    if (discovery_custody["errors"] and not discovery_custody.get("launched", True)
            and not discovery_custody.get("deadline_exceeded", False)):
        step.status = "execution-error"
        step.detail.extend(discovery_custody["errors"])
        return step
    if discovery_code is None or (timeout and elapsed >= timeout):
        step.status = "timeout"
        step.detail.append(f"discovery exhausted the original {timeout}s deadline")
        return step
    if discovery_custody["errors"]:
        step.status = "execution-error"
        step.detail.extend(discovery_custody["errors"])
        return step
    if discovery_code != 0 or declared != [(str(len(selected)), "0")] or len(selected) != len(set(selected)):
        step.status = "execution-error"
        step.detail.append("test discovery did not complete exactly one unique libtest inventory")
        return step
    missing = [selector for selector in filters
               if not any(test_selector_matches(selector, name) for name in selected)]
    if missing:
        step.status = "missing-test"
        step.detail.append(f"no discovered declared control: {missing}")
        return step
    required = {name for name in selected
                if any(test_selector_matches(selector, name) for selector in filters)}
    remaining = max(0.0, timeout - elapsed) if timeout else 0
    options = ["--test-threads=1", "--format", "pretty", "--color", "never"]
    if seeds is not None:
        options.append("--show-output")
    code, out, runtime_elapsed, runtime_custody = cargo_test(
        args, target_dir, mutation, [*filters, *options],
        seeds, remaining, log_path, expected_artifact=artifact)
    elapsed = max(time.monotonic() - started, discovery_elapsed + runtime_elapsed)
    terminals, terminal_owners_valid = serial_test_terminals(out)
    results = [(name, verdict) for name, verdict, _, _ in terminals]
    ran = sorted({name for name, verdict in results if not verdict.startswith("ignored")})
    failed = sorted({name for name, verdict in results if verdict == "FAILED"})
    panics, panic_owners_valid = captured_test_panics(out)
    step = Step(status="pass", seconds=round(elapsed, 1), failed=failed, ran=ran,
                selected=selected, log=str(log_path), discovery_log=str(discovery_log),
                panics=panics, panic_owners_valid=panic_owners_valid, artifact=artifact,
                custody={"discovery": discovery_custody, "runtime": runtime_custody})
    missing = sorted(required - set(ran))
    if (runtime_custody["errors"] and not runtime_custody.get("launched", True)
            and not runtime_custody.get("deadline_exceeded", False)):
        step.status = "execution-error"
        step.detail.extend(runtime_custody["errors"])
    elif code is None or (timeout and elapsed > timeout):
        step.status = "timeout"
        step.detail.append(f"timed out after {timeout}s")
    elif runtime_custody["compiler_errors"] or "error[E" in out or "could not compile" in out:
        step.status = "build-error"
        step.detail = [line for line in out.splitlines() if line.startswith("error")][:5]
    elif runtime_custody["errors"]:
        step.status = "execution-error"
        step.detail.extend(runtime_custody["errors"])
    elif code not in (0, 101) or (code != 0 and not failed):
        step.status = "execution-error"
        step.detail.append(f"cargo exited {code} without a normal completed test failure")
    elif failed:
        step.status = "fail"
        violations = re.findall(r"violation: (.*)", out)
        panics = re.findall(r"panicked at [^\n]*\n([^\n]*)", out)
        step.detail = violations[:3] + panics[:3]
    if missing and step.status in ("pass", "fail"):
        step.detail.append(f"no executed declared control: {missing}")
        step.status = "missing-test"
    if step.status in ("pass", "fail"):
        expected = "FAILED" if step.status == "fail" else "ok"
        passed = sum(verdict == "ok" for _, verdict in results)
        summaries = TEST_COMPLETION.findall(out)
        summary_lines = re.findall(r"^test result:.*$", out, re.M)
        running = list(TEST_RUNNING.finditer(out))
        completions = list(TEST_COMPLETION.finditer(out))
        ordered = (len(running) == len(completions) == 1 and bool(terminals)
                   and running[0].end() < terminals[0][2]
                   and terminals[-1][3] < completions[0].start())
        exact = (len(summary_lines) == len(summaries) == 1
                 and [match.group(1) for match in running] == [str(len(selected))]
                 and ordered and terminal_owners_valid
                 and summaries[0][0] == expected
                 and tuple(map(int, summaries[0][1:5])) == (passed, len(failed), 0, 0)
                 and len(results) == len(selected) and len(ran) == len(results)
                 and set(ran) == set(selected))
        if not exact or code != (101 if failed else 0):
            step.status = "execution-error"
            step.detail.append("cargo did not complete every discovered test exactly once with a matching summary")
        elif seeds is not None:
            account_scenario_seeds(step, out, filters[0], seeds, terminals[-1][3], completions[0].start())
    return step


def build(args, target_dir, mutation, log_path):
    code, out, elapsed, custody = cargo_test(args, target_dir, mutation, [], None, args.timeout_build,
                                    log_path, no_run=True)
    ok = code == 0 and not custody["errors"]
    detail = [] if ok else ([line for line in out.splitlines() if line.startswith("error")][:5]
                            or ["timeout" if code is None else f"cargo exited {code}"])
    return Step(status="pass" if ok else "build-error", seconds=round(elapsed, 1),
                detail=detail + custody["errors"], log=str(log_path), artifact=custody["artifact"],
                custody={"build": custody})


def has_switch(mid, *, core=False, daemon=False, model=False, sdk=False, payment=False, deploy=False, torii=False, norito=False, p2p=False):
    if sum((core, daemon, model, sdk, payment, deploy, torii, norito, p2p)) > 1:
        raise ValueError("a mutation has exactly one implementation owner")
    if p2p:
        cfg, source = "sumeragi_p2p_mutation", REPO / "crates" / "iroha_p2p" / "src"
    elif norito:
        cfg, source = "sumeragi_norito_mutation", REPO / "crates" / "norito" / "src"
    elif torii:
        cfg, source = "sumeragi_torii_mutation", REPO / "crates" / "iroha_torii" / "src"
    elif sdk:
        cfg, source = "sumeragi_sdk_mutation", REPO / "crates" / "iroha" / "src"
    elif payment:
        cfg, source = "sumeragi_sdk_mutation", REPO / "crates" / "iroha_payment" / "src"
    elif deploy:
        cfg, source = "sumeragi_deploy_mutation", REPO / "crates" / "iroha_deploy" / "src"
    elif model:
        cfg, source = "sumeragi_model_mutation", REPO / "crates" / "iroha_data_model" / "src"
    elif daemon:
        cfg, source = "sumeragi_daemon_mutation", REPO / "crates" / "irohad" / "src"
    else:
        cfg = "sumeragi_core_mutation" if core else "sumeragi_mutation"
        source = REPO / "crates" / "iroha_core" / "src" if core else CRATE_SRC
    needle = f'{cfg} = "{mid}"'
    return any(needle in p.read_text() for p in source.rglob("*.rs"))



def run_grouped_steps(args, target_dir, mutation, groups, seeds, timeout, logs, stem, artifact=None):
    """Retain every invocation and refuse an aggregate pass or kill on any step error."""
    steps = []
    for index, filters in enumerate(groups):
        log = logs / f"{stem}.{index:03d}.log"
        if not filters:
            step = Step(status="missing-test", detail=["no selectors for this invocation"], log=str(log))
        else:
            step = run_step(args, target_dir, mutation, filters, seeds, timeout, log, artifact)
        steps.append({"filters": list(filters), "deadline_seconds": timeout,
                      "seeds": seeds, **step.__dict__,
                      "required_failed": required_test_failures(filters, step.failed)})
    errors = [step["status"] for step in steps if step["status"] not in ("pass", "fail")]
    status = (errors[0] if errors else "fail" if any(step["status"] == "fail" for step in steps)
              else "pass" if steps else "missing-test")
    return {"status": status,
            "seconds": round(sum(step["seconds"] for step in steps), 1),
            "failed": sorted({name for step in steps for name in step["failed"]}),
            "required_failed": sorted({name for step in steps for name in step["required_failed"]}),
            "ran": sorted({name for step in steps for name in step["ran"]}),
            "selected": sorted({name for step in steps for name in step["selected"]}),
            "steps": steps}


def evaluate(args, target_dir, mu):
    logs = args.target_dir / "logs"
    result = {"id": mu.id, "site": mu.site, "named_tests": list(mu.tests),
              "scenarios": [SCENARIOS[s] for s in mu.scenarios]}
    if not mu.tests:
        result.update(verdict="error", reason="no named test selectors")
        return result
    started = time.monotonic()
    if getattr(args, "p2p", False):
        present = has_switch(mu.id, p2p=True)
    elif getattr(args, "norito", False):
        present = has_switch(mu.id, norito=True)
    elif getattr(args, "torii", False):
        present = has_switch(mu.id, torii=True)
    elif getattr(args, "sdk", False):
        present = has_switch(mu.id, sdk=True)
    elif getattr(args, "payment", False):
        present = has_switch(mu.id, payment=True)
    elif getattr(args, "deploy", False):
        present = has_switch(mu.id, deploy=True)
    elif getattr(args, "model", False):
        present = has_switch(mu.id, model=True)
    elif getattr(args, "daemon", False):
        present = has_switch(mu.id, daemon=True)
    else:
        present = has_switch(mu.id, core=True) if getattr(args, "core", False) else has_switch(mu.id)
    if not present:
        result.update(verdict="error", reason="no cfg switch for this id in the crate")
        return result
    b = build(args, target_dir, mu.id, logs / f"{mu.id}.build.log")
    result["build"] = b.__dict__
    if b.status != "pass":
        result.update(verdict="error", reason="mutant does not build")
        return result
    named = run_step(args, target_dir, mu.id, mu.tests, None, args.timeout_test,
                     logs / f"{mu.id}.named.log", b.artifact)
    named_failed = required_test_failures(mu.tests, named.failed)
    result["named"] = {**named.__dict__, "required_failed": named_failed}
    killed_by_test = named.status == "fail" and bool(named_failed)
    causal_failures = None
    if mu.causes and named.status == "fail":
        causal_failures = {
            name: (named.panic_owners_valid and name in named_failed
                   and expected_test_failure(name, expected, named.panics.get(name)))
            for name, expected in zip(mu.tests, mu.causes)
        }
        result["named"]["causal_failures"] = causal_failures
        killed_by_test = all(causal_failures.values())
    scen = None
    if mu.scenarios and not args.fast:
        groups = [(scenario,) for scenario in dict.fromkeys(SCENARIOS[s] for s in mu.scenarios)]
        scen = run_grouped_steps(args, target_dir, mu.id, groups, args.seeds,
                                 args.timeout_scenario, logs, f"{mu.id}.scenario", b.artifact)
        result["scenario"] = scen
    killed_by_scenario = scen is not None and scen["status"] == "fail" and bool(scen["required_failed"])
    if named.status not in ("pass", "fail"):
        result.update(verdict="error", reason=f"named tests: {named.status}")
    elif causal_failures is not None and not killed_by_test:
        result.update(verdict="error", reason="named tests: every declared causal control must fail at its exact owned assertion")
    elif named.status == "fail" and not killed_by_test:
        result.update(verdict="error", reason="named tests: only additional substring-selected tests failed")
    elif scen is not None and scen["status"] not in ("pass", "fail"):
        result.update(verdict="error", reason=f"scenarios: {scen['status']}")
    elif scen is not None and any(step["status"] == "fail" and not step["required_failed"]
                                  for step in scen["steps"]):
        result.update(verdict="error", reason="scenarios: only additional substring-selected tests failed")
    elif killed_by_test:
        result["verdict"] = "killed_by_test"
    elif killed_by_scenario:
        result["verdict"] = "killed_by_scenario_only"
    else:
        result["verdict"] = "survived"
    result["seconds"] = round(time.monotonic() - started, 1)
    return result


def evaluate_baseline(args, target_dir, mutations):
    logs = args.target_dir / "logs"
    result = {"id": "baseline"}
    b = build(args, target_dir, None, logs / "baseline.build.log")
    result["build"] = b.__dict__
    if b.status != "pass":
        result["verdict"] = "error"
        return result
    # Preserve each mutation's exact named-selector tuple as its original step.
    # The baseline de-duplicates tuples, rather than merging unrelated steps.
    groups = sorted({tuple(mu.tests) for mu in mutations})
    named = run_grouped_steps(args, target_dir, None, groups, None, args.timeout_test,
                             logs, "baseline.named", b.artifact)
    result["named"] = named
    ok = named["status"] == "pass"
    scenarios = sorted({SCENARIOS[s] for mu in mutations for s in mu.scenarios})
    if scenarios and not args.fast:
        scen = run_grouped_steps(args, target_dir, None, [(s,) for s in scenarios],
                                 args.seeds, args.timeout_scenario, logs, "baseline.scenario", b.artifact)
        result["scenario"] = scen
        ok = ok and scen["status"] == "pass"
    result["verdict"] = "pass" if ok else "fail"
    return result


def passing_unmutated(baseline, phase, selectors):
    """Tests that completed and passed in the baseline step of this exact selector tuple."""
    steps = ((baseline or {}).get(phase) or {}).get("steps", [])
    return {name for step in steps
            if step["filters"] == list(selectors) and step["status"] in ("pass", "fail")
            for name in step["ran"] if name not in step["failed"]}


def require_passing_baseline(result, mu, baseline):
    """Withdraw a kill whose controls have no passing unmutated result; return whether it was.

    The mutant's verdict sees only the mutant run, where a control that is broken anyway looks
    like a kill. A baseline that passed as a whole ran and passed every selected control, also
    when a later source observation error replaced its verdict; that error fails the gate itself.
    """
    verdict = result["verdict"]
    if (verdict not in ("killed_by_test", "killed_by_scenario_only")
            or (baseline or {}).get("execution_verdict", (baseline or {}).get("verdict")) == "pass"):
        return False
    if verdict == "killed_by_test":
        failed = result.get("named", {}).get("required_failed", [])
        passing = passing_unmutated(baseline, "named", mu.tests)
    else:
        failed = result.get("scenario", {}).get("required_failed", [])
        passing = set().union(*(passing_unmutated(baseline, "scenario", (SCENARIOS[s],))
                                for s in mu.scenarios))
    broken = sorted(set(failed) - passing)
    result["not_passing_unmutated"] = broken
    # Every declared causal control is part of the kill; without causes one control suffices.
    if failed and (not broken if mu.causes else len(broken) < len(set(failed))):
        return False
    result.update(verdict="not_proven", execution_verdict=verdict,
                  reason="no passing unmutated result for "
                         + (", ".join(broken) or "any failed control"))
    return True


def main():
    parser = argparse.ArgumentParser(
        description="Sumeragi §13.4 mutation gate: every mutation must be killed by its named "
                    "deterministic test (then by its randomized scenario); the unmutated build "
                    "must pass.",
        formatter_class=argparse.RawDescriptionHelpFormatter, epilog=__doc__)
    owner = parser.add_mutually_exclusive_group()
    owner.add_argument("--core", action="store_true",
                       help="qualify registered production iroha_core rules with their Core tests")
    owner.add_argument("--daemon", action="store_true",
                       help="qualify registered irohad_lib integration rules with daemon unit tests")
    owner.add_argument("--model", action="store_true",
                       help="qualify registered DataModel resource-custody rules with Model unit tests in the test profile")
    owner.add_argument("--sdk", action="store_true",
                       help="qualify registered SDK public-read rules with owning unit tests in the test profile")
    owner.add_argument("--payment", action="store_true",
                       help="qualify durable payment workflow rules with iroha_payment unit tests in the test profile")
    owner.add_argument("--deploy", action="store_true",
                       help="qualify registered Deploy managed-bootstrap custody rules with owning unit tests in the test profile")
    owner.add_argument("--torii", action="store_true",
                       help="qualify registered Torii canonical-outcome custody rules with owning unit tests in the test profile")
    owner.add_argument("--norito", action="store_true",
                       help="qualify registered Norito decode-origin and JSON resource rules with owning unit tests in the test profile")
    owner.add_argument("--p2p", action="store_true",
                       help="qualify P2P receive-credit custody and signed hello rules with owning unit tests in the test profile")
    parser.add_argument("--only", help="comma-separated mutation ids (default: all)")
    parser.add_argument("--jobs", type=int, default=1,
                        help="parallel jobs, each with its own target sub-directory")
    parser.add_argument("--fast", action="store_true",
                        help="named deterministic tests only (skip the randomized scenarios)")
    parser.add_argument("--seeds", type=int, default=200,
                        help="SUMERAGI_SIM_SEEDS for the scenarios (default 200)")
    parser.add_argument("--target-dir", type=Path,
                        help="dedicated target root (default: target/sumeragi-mutants or target/sumeragi-<owner>-mutants for a selected owner)")
    parser.add_argument("--skip-baseline", action="store_true",
                        help="do not run the unmutated build")
    parser.add_argument("--strict", action="store_true",
                        help="also fail when a mutation is killed only by its scenario "
                             "(the literal §13.4 CI rule)")
    parser.add_argument("--core-profile", choices=("release", "test"),
                        help="Core-only build profile (default: test); identical for baseline and mutant")
    parser.add_argument("--timeout-build", type=int, default=1200,
                        help="seconds per build deadline (0 disables its deadline)")
    parser.add_argument("--timeout-test", type=int, default=900,
                        help="seconds per named-selector tuple deadline (0 disables its deadline)")
    parser.add_argument("--timeout-scenario", type=int, default=3600,
                        help="seconds per scenario deadline (0 disables its deadline)")
    parser.add_argument("--list", action="store_true", help="print the mutation table and exit")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    if not 1 <= args.seeds <= (1 << 64) - 1:
        parser.error("--seeds must be a positive u64 count")
    if args.strict and args.skip_baseline:
        parser.error("--strict requires the unmutated baseline")
    if args.target_dir is None:
        name = ("sumeragi-p2p-mutants" if args.p2p else
                "sumeragi-norito-mutants" if args.norito else
                "sumeragi-torii-mutants" if args.torii else
                "sumeragi-sdk-mutants" if args.sdk else
                "sumeragi-payment-mutants" if args.payment else
                "sumeragi-deploy-mutants" if args.deploy else
                "sumeragi-model-mutants" if args.model else
                "sumeragi-daemon-mutants" if args.daemon else
                "sumeragi-core-mutants" if args.core else "sumeragi-mutants")
        args.target_dir = REPO / "target" / name
    args.target_dir = args.target_dir.resolve()
    if args.core_profile is not None and not args.core:
        parser.error("--core-profile requires --core; protocol and daemon qualification use release")
    table = (P2P_MUTATIONS if args.p2p else NORITO_MUTATIONS if args.norito else TORII_MUTATIONS if args.torii else SDK_MUTATIONS if args.sdk else
             PAYMENT_MUTATIONS if args.payment else DEPLOY_MUTATIONS if args.deploy else
             MODEL_MUTATIONS if args.model else DAEMON_MUTATIONS if args.daemon else
             CORE_MUTATIONS if args.core else MUTATIONS)
    by_id = index_mutations(table)
    if min(args.timeout_build, args.timeout_test, args.timeout_scenario) < 0:
        parser.error("timeouts must be nonnegative; 0 waits without terminating a command")

    if args.list:
        for mu in table:
            print(f"{mu.id:22} {', '.join(mu.tests):60} {' '.join(mu.scenarios) or '-':10} "
                  f"{mu.site}")
        return 0

    selected = table
    if args.only is not None:
        wanted = [x.strip() for x in args.only.split(",") if x.strip()]
        if not wanted:
            parser.error("--only must select at least one mutation id")
        if len(wanted) != len(set(wanted)):
            parser.error("--only contains duplicate mutation ids")
        unknown = [x for x in wanted if x not in by_id]
        if unknown:
            parser.error(f"unknown mutation id(s): {', '.join(unknown)}")
        selected = [by_id[x] for x in wanted]
    # A campaign never reuses an earlier campaign's evidence paths. A refused capture would
    # otherwise truncate that run's raw build log, compiler probe and receipt before naming
    # the conflict.
    logs = args.target_dir / "logs"
    prefixes = ([] if args.skip_baseline else ["baseline."]) + [f"{mu.id}." for mu in selected]
    held = (sorted(entry.name for entry in logs.iterdir()
                   if any(entry.name.startswith(prefix) for prefix in prefixes))
            if logs.is_dir() else [])
    if held:
        parser.error(f"{logs} already holds evidence for the selected work ({len(held)} "
                     f"entries, first {held[0]}); choose a fresh --target-dir")
    args.target_dir.mkdir(parents=True, exist_ok=True)

    source = {"before": None, "after": None, "errors": [],
              "scope": "campaign-boundary manifest and per-work-item Git state; not a source seal"}
    try:
        source["before"] = workspace_source_observation(REPO)
    except Exception as error:
        source["errors"].append(f"initial source observation: {type(error).__name__}: {error}")
    expected_git = ({key: source["before"][key] for key in ("root", "branch")}
                    if source["before"] is not None else None)

    work = queue.Queue()
    if not args.skip_baseline:
        work.put(("baseline", None))
    for mu in selected:
        work.put(("mutation", mu))
    results = {}
    lock = threading.Lock()
    total = len(selected) + (0 if args.skip_baseline else 1)
    done = [0]

    def worker(index):
        target_dir = args.target_dir / f"job{index}"
        while True:
            try:
                kind, mu = work.get_nowait()
            except queue.Empty:
                return
            git_state = {"before": None, "after": None, "errors": []}
            try:
                try:
                    if expected_git is None:
                        raise RuntimeError("campaign lacks its original source observation")
                    git_state["before"] = workspace_source_git_state(REPO)
                    if git_state["before"] != expected_git:
                        raise RuntimeError("workspace branch changed before work item")
                except Exception as error:
                    git_state["errors"].append(f"{type(error).__name__}: {error}")
                    raise
                if kind == "baseline":
                    res = evaluate_baseline(args, target_dir, selected)
                else:
                    res = evaluate(args, target_dir, mu)
            except Exception as error:
                # A local guard/build/reader failure is an error for this original
                # work item, never a test kill. Do not catch process interrupts.
                res = {"id": "baseline" if kind == "baseline" else mu.id,
                       "verdict": "error",
                       "reason": f"worker evaluation raised {type(error).__name__}: {error}"}
            if expected_git is not None:
                try:
                    git_state["after"] = workspace_source_git_state(REPO)
                    if git_state["after"] != expected_git:
                        raise RuntimeError("workspace branch changed during work item")
                except Exception as error:
                    git_state["errors"].append(f"{type(error).__name__}: {error}")
                    res["execution_verdict"] = res["verdict"]
                    res.update(verdict="error", reason="work-item source Git state changed or became unavailable")
            res["source_git"] = git_state
            with lock:
                results[res["id"]] = res
                done[0] += 1
                extra = res.get("reason", "")
                failed = res.get("named", {}).get("failed", [])
                verdict = res["verdict"]
                if (verdict.startswith("killed") and not args.skip_baseline
                        and results.get("baseline", {}).get("verdict") != "pass"):
                    verdict += " (pending the baseline)"
                print(f"[{done[0]}/{total}] {res['id']}: {verdict} {extra} "
                      f"{' '.join(t.split('::')[-1] for t in failed)}", flush=True)

    threads = [threading.Thread(target=worker, args=(i,), daemon=True)
               for i in range(max(1, args.jobs))]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    try:
        source["after"] = workspace_source_observation(REPO)
        if source["after"] != source["before"]:
            source["errors"].append("workspace source or branch changed during the campaign")
    except Exception as error:
        source["errors"].append(f"final source observation: {type(error).__name__}: {error}")
    refused_git = [identity for identity, result in sorted(results.items())
                   if result["source_git"]["errors"]]
    if refused_git:
        source["errors"].append("work-item source Git state refused: " + ", ".join(refused_git))
    source["boundaries_match"] = source["before"] is not None and source["before"] == source["after"]
    source["unchanged"] = source["boundaries_match"] and not source["errors"]

    if not args.skip_baseline:
        for mu in selected:
            if require_passing_baseline(results[mu.id], mu, results.get("baseline")):
                print(f"{mu.id}: not_proven {results[mu.id]['reason']}", flush=True)

    verdicts = {}
    for mu in selected:
        verdicts.setdefault(results[mu.id]["verdict"], []).append(mu.id)
    baseline = results.get("baseline")
    summary = {
        "source": "pass" if source["unchanged"] else "error",
        "baseline": baseline["verdict"] if baseline else ("skipped" if args.skip_baseline else "error"),
        "mutations": len(selected),
        "killed_by_test": verdicts.get("killed_by_test", []),
        "killed_by_scenario_only": verdicts.get("killed_by_scenario_only", []),
        "not_proven": verdicts.get("not_proven", []),
        "survived": verdicts.get("survived", []),
        "error": verdicts.get("error", []),
        "scenario_missed": [mu.id for mu in selected
                            if results[mu.id].get("scenario", {}).get("status") == "pass"],
    }
    report = {
        "generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "command": sys.argv,
        "package": package_options(args)[0],
        "profile": ("test" if args.model or args.sdk or args.payment or args.deploy or args.torii or args.norito or args.p2p else
                    (args.core_profile or "test") if args.core else "release"),
        "seeds": None if args.fast else args.seeds,
        "fast": args.fast,
        "summary": summary,
        "source": source,
        "baseline": baseline,
        "mutations": [results[mu.id] for mu in selected],
    }
    report_path = args.target_dir / "report.json"
    report_path.write_text(json.dumps(report, indent=1))
    print(json.dumps(summary, indent=1))
    print(f"report: {report_path}")
    failed = (summary["source"] != "pass"
              or summary["baseline"] not in ("pass", "skipped")
              or summary["survived"] or summary["error"] or summary["not_proven"]
              or (args.strict and summary["killed_by_scenario_only"]))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(capture_runtime(sys.argv[2:]) if sys.argv[1:2] == ["--capture-runtime"] else main())
