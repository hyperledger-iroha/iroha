use std::{collections::BTreeSet, fs, time::Duration};

use eyre::Result;
use iroha::{
    client::TxConfirmationStatus,
    crypto::Hash,
    data_model::{
        block::consensus::{
            COMMITTED_LANE_STATUS_APPLICATION_RECEIPT_CONFLICTS_WITH_PREFLIGHT as STATUS_RECEIPT_CONFLICT,
            COMMITTED_LANE_STATUS_AWAITING_EXECUTABLE_PAYLOAD as STATUS_AWAITING_PAYLOAD,
            COMMITTED_LANE_STATUS_AWAITING_PREDECESSOR_APPLICATION as STATUS_AWAITING_PREDECESSOR,
            COMMITTED_LANE_STATUS_PAYLOAD_AVAILABLE_AWAITING_EXECUTOR as STATUS_AWAITING_EXECUTOR,
            COMMITTED_LANE_STATUS_PAYLOAD_PREFLIGHT_REJECTED_AWAITING_STATE_APPLICATION as STATUS_PREFLIGHT_REJECTED,
            COMMITTED_LANE_STATUS_PAYLOAD_PREFLIGHTED_AWAITING_STATE_APPLICATION as STATUS_PREFLIGHTED,
            COMMITTED_LANE_STATUS_PAYLOAD_RECOVERED_AWAITING_STATE_APPLICATION as STATUS_RECOVERED,
            COMMITTED_LANE_STATUS_STATE_APPLIED_BY_CANONICAL_BLOCK as STATUS_CANONICAL_APPLIED,
            COMMITTED_LANE_STATUS_STATE_APPLIED_BY_DIRECT_EXECUTION as STATUS_DIRECT_APPLIED,
        },
        nexus::{DataSpaceId, LaneId},
    },
};
use norito::codec::Encode;
use tempfile::tempdir;

use super::*;
use super::{
    PUBLIC_PROFILE_ELASTIC_LANE_ID as PUBLIC_ELASTIC_LANE,
    PUBLIC_PROFILE_EXPANDED_PROVISIONED_LANES as PUBLIC_EXPANDED_LANES,
    PUBLIC_PROFILE_INITIAL_PROVISIONED_LANES as PUBLIC_BASE_LANES,
    autoscale_soak_duration_from_env_value as soak_duration_from_value,
    committed_lane_block_is_certified as block_is_certified,
    contraction_observed_on_quorum_peers as contracted_on_quorum,
    contraction_observed_on_quorum_peers_for_profile as profile_contracted,
    elastic_lane_storage_progressed as storage_progressed,
    expansion_observed_on_quorum_or_scale_out_transition as expanded_or_scaled_out,
    expansion_observed_on_quorum_or_scale_out_transition_for_lane as expanded_or_scaled_out_for_lane,
    expansion_observed_on_quorum_peers as expanded_on_quorum,
    expansion_observed_on_quorum_peers_for_lane as lane_expanded,
    expansion_observed_on_storage_for_count as storage_count_expanded,
    expansion_observed_on_storage_for_lane_count as storage_profile_expanded,
    expansion_probe_top_up_tx_count as probe_tx_count,
    expansion_scaled_top_up_tx_count as scaled_tx_count,
    four_peer_byzantine_fault_layer as byzantine_fault_layer,
    is_autoscale_elastic_storage_segment as is_elastic_storage,
    peer_committed_lane_block_snapshot as committed_block,
    peer_direct_applied_committed_lane_block_snapshot as direct_applied_block,
    peers_with_direct_applied_committed_lane_block_for_lane as direct_applied_block_peer_count,
    peers_with_elastic_storage_progress as storage_progress_peer_count,
    scale_in_transition_quorum_satisfied as scale_in_quorum,
    scale_out_transition_observed_on_quorum_peers as scale_out_quorum,
    should_require_scale_in_transition as requires_scale_in,
    should_require_scale_in_transition_for_lane as requires_scale_in_for_lane,
    tx_confirmation_status_counts_as_load_activity as tx_counts_as_load,
    tx_confirmation_status_counts_as_post_cycle_progress as tx_counts_as_progress,
    validate_lane_drain_lifecycle_order as validate_drain_order,
    validate_load_submission_outcome as validate_submission,
};

fn status_with_declared_lanes(lane_ids: &[u32]) -> PeerStatusSnapshot {
    PeerStatusSnapshot {
        lanes: lane_ids
            .iter()
            .map(|&lane_id| lane_status(lane_id, 1_000, 1))
            .collect(),
        lane_governance_ids: lane_ids.to_vec(),
        commit_signatures_required: 3,
        commit_qc_validator_set_len: 4,
        txs_approved: 10,
        blocks_non_empty: 10,
        ..PeerStatusSnapshot::default()
    }
}

fn lane_status(lane_id: u32, capacity: u64, committed: u64) -> LaneStatusSnapshot {
    LaneStatusSnapshot {
        lane_id,
        capacity,
        committed,
    }
}

fn lane_commitment(
    lane_id: u32,
    block_height: u64,
    tx_count: u64,
    teu_total: u64,
) -> LaneCommitmentSnapshot {
    LaneCommitmentSnapshot {
        lane_id,
        block_height,
        tx_count,
        teu_total,
    }
}

fn lane_validator(
    lane_id: u32,
    active: u64,
    pending_activation: u64,
    jailed: u64,
    exiting: u64,
    max_activation_epoch: u64,
    max_activation_height: u64,
) -> LaneValidatorSnapshot {
    LaneValidatorSnapshot {
        lane_id,
        total: 4,
        active,
        pending_activation,
        jailed,
        exiting,
        max_activation_epoch,
        max_activation_height,
    }
}

fn elastic_lane_status(capacity: u64, committed: u64) -> LaneStatusSnapshot {
    lane_status(PUBLIC_ELASTIC_LANE, capacity, committed)
}

fn elastic_lane_commitment(
    block_height: u64,
    tx_count: u64,
    teu_total: u64,
) -> LaneCommitmentSnapshot {
    lane_commitment(PUBLIC_ELASTIC_LANE, block_height, tx_count, teu_total)
}

fn elastic_lane_validator(
    active: u64,
    pending_activation: u64,
    jailed: u64,
    exiting: u64,
    max_activation_epoch: u64,
    max_activation_height: u64,
) -> LaneValidatorSnapshot {
    lane_validator(
        PUBLIC_ELASTIC_LANE,
        active,
        pending_activation,
        jailed,
        exiting,
        max_activation_epoch,
        max_activation_height,
    )
}

fn peer_status(
    lanes: &[(u32, u64, u64)],
    lane_governance_ids: &[u32],
    progress: u64,
) -> PeerStatusSnapshot {
    PeerStatusSnapshot {
        lanes: lanes
            .iter()
            .map(|&(lane_id, capacity, committed)| lane_status(lane_id, capacity, committed))
            .collect(),
        lane_governance_ids: lane_governance_ids.to_vec(),
        commit_signatures_required: 3,
        commit_qc_validator_set_len: 4,
        txs_approved: progress,
        blocks_non_empty: progress,
        ..PeerStatusSnapshot::default()
    }
}

fn with_lane_activity(
    statuses: &[PeerStatusSnapshot],
    lane_id: u32,
    capacity: u64,
    committed: u64,
) -> Vec<PeerStatusSnapshot> {
    let mut statuses = statuses.to_vec();
    for lane in statuses.iter_mut().flat_map(|peer| &mut peer.lanes) {
        if lane.lane_id == lane_id {
            (lane.capacity, lane.committed) = (capacity, committed);
        }
    }
    statuses
}

fn with_lane_commitments(
    mut status: PeerStatusSnapshot,
    commitments: &[(u32, u64, u64, u64)],
) -> PeerStatusSnapshot {
    status.lane_commitments = commitments
        .iter()
        .map(|&(lane_id, block_height, tx_count, teu_total)| {
            lane_commitment(lane_id, block_height, tx_count, teu_total)
        })
        .collect();
    status
}

fn with_lane_validators(
    mut status: PeerStatusSnapshot,
    lane_validators: Vec<LaneValidatorSnapshot>,
) -> PeerStatusSnapshot {
    status.lane_validators = lane_validators;
    status
}

fn with_committed_lane_blocks(
    mut status: PeerStatusSnapshot,
    committed_lane_blocks: Vec<CommittedLaneBlockSnapshot>,
) -> PeerStatusSnapshot {
    status.committed_lane_blocks = committed_lane_blocks;
    status
}

fn drift_committed_block(
    mut block: CommittedLaneBlockSnapshot,
    field: &str,
) -> CommittedLaneBlockSnapshot {
    let drift_hash = Hash::new(format!("autoscale-localnet-{field}-drift"));
    match field {
        "commit-signer" => block.commit_qc_signer_count += 1,
        "descriptor-hash" => block.descriptor_hash = drift_hash,
        "proposal-hash" => block.proposal_hash = drift_hash,
        "subject-hash" => block.subject_hash = drift_hash,
        "payload-ownership-hash" => block.payload_ownership_hash = drift_hash,
        "rbc-instance-hash" => block.rbc_instance_hash = drift_hash,
        "qc-mode" => block.qc_mode_tag.push_str(":drift"),
        _ => unreachable!("unknown committed-block drift field"),
    }
    block
}

fn quorum_snapshot(peer: PeerStatusSnapshot) -> Vec<PeerStatusSnapshot> {
    let mut snapshot = vec![peer; 3];
    snapshot.push(PeerStatusSnapshot::default());
    snapshot
}

fn quorum_mutated(
    baseline: &[PeerStatusSnapshot],
    mut mutate: impl FnMut(&mut PeerStatusSnapshot),
) -> Vec<PeerStatusSnapshot> {
    let mut snapshot = baseline.to_vec();
    snapshot.iter_mut().take(3).for_each(&mut mutate);
    snapshot
}

fn quorum_pair_mutated(
    baseline: &[PeerStatusSnapshot],
    mut mutate: impl FnMut(&mut PeerStatusSnapshot, &mut PeerStatusSnapshot),
) -> (Vec<PeerStatusSnapshot>, Vec<PeerStatusSnapshot>) {
    let mut before = baseline.to_vec();
    let mut after = baseline.to_vec();
    before
        .iter_mut()
        .zip(after.iter_mut())
        .take(3)
        .for_each(|(before, after)| mutate(before, after));
    (before, after)
}

fn storage_snapshot(segments: &[&str]) -> Vec<(usize, Vec<String>)> {
    vec![
        (
            0,
            segments
                .iter()
                .map(|segment| (*segment).to_owned())
                .collect()
        );
        4
    ]
}

fn public_storage_snapshot_profile(snapshot: &[(usize, Vec<String>)]) -> (bool, bool) {
    (
        storage_count_expanded(snapshot, PUBLIC_EXPANDED_LANES),
        storage_profile_expanded(snapshot, PUBLIC_EXPANDED_LANES, PUBLIC_ELASTIC_LANE),
    )
}

fn public_storage_profile(segments: &[&str]) -> (bool, bool) {
    public_storage_snapshot_profile(&storage_snapshot(segments))
}

fn storage_stats(file_count: u64, total_bytes: u64, modified_ms: u64) -> ElasticLaneStorageStats {
    ElasticLaneStorageStats {
        file_count,
        total_bytes,
        newest_modified_unix_ms: modified_ms,
    }
}

fn assert_escalating_load_profile(load_tx_count: fn(usize) -> usize) {
    for (attempt, multiplier) in [(0, 1), (1, 1), (2, 2), (3, 3), (4, 4)] {
        assert_eq!(
            load_tx_count(attempt),
            super::STRICT_CYCLE_LOAD_TX_COUNT * multiplier
        );
    }
}

fn public_profile_expansion_count(
    snapshot: &[PeerStatusSnapshot],
    baseline: Option<&[PeerStatusSnapshot]>,
) -> usize {
    peers_with_expanded_lane_signal(snapshot, baseline, PUBLIC_ELASTIC_LANE)
}

fn public_profile_expanded(
    snapshot: &[PeerStatusSnapshot],
    baseline: Option<&[PeerStatusSnapshot]>,
) -> bool {
    lane_expanded(snapshot, baseline, PUBLIC_ELASTIC_LANE, 3)
}

fn public_profile_contracted(snapshot: &[PeerStatusSnapshot]) -> bool {
    profile_contracted(snapshot, PUBLIC_BASE_LANES, PUBLIC_ELASTIC_LANE, 3)
}

fn assert_public_profile_evidence_rejected(
    snapshot: &[PeerStatusSnapshot],
    baseline: &[PeerStatusSnapshot],
) {
    assert!(!public_profile_contracted(snapshot));
    assert_eq!(public_profile_expansion_count(snapshot, Some(baseline)), 0);
}

fn assert_no_public_expansion(snapshot: &[PeerStatusSnapshot], baseline: &[PeerStatusSnapshot]) {
    assert_eq!(public_profile_expansion_count(snapshot, Some(baseline)), 0);
    assert!(!public_profile_expanded(snapshot, Some(baseline)));
}

fn relay_snapshot(
    lane_id: u32,
    dataspace_id: u64,
    block_height: u64,
    descriptor_hash: Option<Hash>,
    merge_admissible: bool,
) -> LaneRelaySnapshot {
    LaneRelaySnapshot {
        lane_id,
        dataspace_id,
        lane_incarnation: Hash::new(format!(
            "autoscale-localnet-relay-incarnation:{lane_id}:{dataspace_id}"
        )),
        block_height,
        descriptor_hash,
        merge_admissible,
    }
}

fn descriptor_relay(lane_id: u32, dataspace_id: u64, block_height: u64) -> LaneRelaySnapshot {
    relay_snapshot(
        lane_id,
        dataspace_id,
        block_height,
        Some(Hash::new(format!(
            "autoscale-localnet-relay-descriptor:{lane_id}:{dataspace_id}:{block_height}"
        ))),
        true,
    )
}

fn status_with_commit_quorum(
    commit_signatures_required: u64,
    commit_qc_validator_set_len: u64,
) -> PeerStatusSnapshot {
    PeerStatusSnapshot {
        commit_signatures_required,
        commit_qc_validator_set_len,
        ..PeerStatusSnapshot::default()
    }
}

fn commit_statuses(values: &[(u64, u64)]) -> Vec<PeerStatusSnapshot> {
    values
        .iter()
        .map(|&(required, validator_len)| status_with_commit_quorum(required, validator_len))
        .collect()
}

fn assert_quorum_timeout_error(observation: &CommitQuorumObservation, expected: &str) {
    let error = observation
        .timeout_error("quorum unit")
        .expect("invalid quorum evidence should be terminal after timeout");
    assert!(error.contains(expected), "unexpected quorum error: {error}");
}

#[test]
fn commit_quorum_observation_requires_consistent_explicit_quorum() {
    assert_eq!(
        commit_quorum_observation(&commit_statuses(&[(3, 4); 4]), 4),
        CommitQuorumObservation::Ready {
            quorum_required: 3,
            source: CommitQuorumSource::RequiredStatus
        }
    );

    let conflicting =
        commit_quorum_observation(&commit_statuses(&[(2, 4), (3, 4), (3, 4), (0, 4)]), 4);
    assert_eq!(
        conflicting,
        CommitQuorumObservation::ConflictingRequired {
            observed: vec![2, 3, 3]
        }
    );
    assert_quorum_timeout_error(&conflicting, "conflicting commit quorum values");

    let conflicting_len =
        commit_quorum_observation(&commit_statuses(&[(3, 4), (3, 5), (3, 4), (3, 0)]), 4);
    assert_eq!(
        conflicting_len,
        CommitQuorumObservation::ConflictingValidatorSetLen {
            observed: vec![4, 5, 4]
        }
    );
    assert_quorum_timeout_error(
        &conflicting_len,
        "conflicting commit-QC validator-set lengths",
    );
}

#[test]
fn commit_quorum_observation_rejects_invalid_explicit_quorum() {
    let observation = commit_quorum_observation(&commit_statuses(&[(5, 4); 4]), 4);
    assert_eq!(
        observation,
        CommitQuorumObservation::InvalidRequired {
            quorum_required: 5,
            peer_count: 4,
            observed: vec![5, 5, 5, 5]
        }
    );
    assert_quorum_timeout_error(&observation, "invalid commit quorum value");
}

#[test]
fn commit_quorum_observation_rejects_downgraded_explicit_quorum() {
    for validator_len in [4, 0] {
        let observation = commit_quorum_observation(&commit_statuses(&[(2, validator_len); 4]), 4);
        assert_eq!(
            observation,
            CommitQuorumObservation::InvalidRequired {
                quorum_required: 2,
                peer_count: 4,
                observed: vec![2, 2, 2, 2]
            }
        );
        assert_quorum_timeout_error(&observation, "invalid commit quorum value");
    }

    assert_eq!(
        commit_quorum_observation(&commit_statuses(&[(2, 2); 4]), 4),
        CommitQuorumObservation::Ready {
            quorum_required: 2,
            source: CommitQuorumSource::RequiredStatus
        },
        "consistent smaller validator-set evidence may explain the quorum"
    );
}

#[test]
fn commit_quorum_observation_derives_only_from_consistent_validator_set_len() {
    assert_eq!(
        commit_quorum_observation(&commit_statuses(&[(0, 4); 4]), 4),
        CommitQuorumObservation::Ready {
            quorum_required: 3,
            source: CommitQuorumSource::ValidatorSetLen
        }
    );

    let conflicting =
        commit_quorum_observation(&commit_statuses(&[(0, 4), (0, 5), (0, 4), (0, 0)]), 4);
    assert_eq!(
        conflicting,
        CommitQuorumObservation::ConflictingValidatorSetLen {
            observed: vec![4, 5, 4]
        }
    );
    assert_quorum_timeout_error(&conflicting, "conflicting commit-QC validator-set lengths");

    let invalid = commit_quorum_observation(&commit_statuses(&[(0, 5); 4]), 4);
    assert!(matches!(
        invalid,
        CommitQuorumObservation::InvalidValidatorSetLen {
            validator_set_len: 5,
            derived_quorum: Some(_),
            peer_count: 4
        }
    ));
    assert_quorum_timeout_error(&invalid, "invalid derived quorum");

    let no_evidence = vec![PeerStatusSnapshot::default(); 4];
    assert_eq!(
        commit_quorum_observation(&no_evidence, 4),
        CommitQuorumObservation::NoEvidence
    );
    assert!(
        CommitQuorumObservation::NoEvidence
            .timeout_error("quorum unit")
            .is_none()
    );
}

fn certified_lane_block_status(
    lane_id: u32,
    height: u64,
    prepare_signers: u32,
    commit_signers: u32,
) -> CommittedLaneBlockSnapshot {
    CommittedLaneBlockSnapshot {
        lane_id,
        dataspace_id: 0,
        lane_incarnation: Hash::new(format!("autoscale-localnet-incarnation:{lane_id}:{height}")),
        lane_block_height: height,
        lane_block_view: 0,
        descriptor_hash: Hash::new(format!("autoscale-localnet-descriptor:{lane_id}:{height}")),
        proposal_hash: Hash::new(format!("autoscale-localnet-proposal:{lane_id}:{height}")),
        subject_hash: Hash::new(format!("autoscale-localnet-subject:{lane_id}:{height}")),
        payload_ownership_hash: Hash::new(format!(
            "autoscale-localnet-payload-ownership:{lane_id}:{height}",
        )),
        rbc_instance_hash: Hash::new(format!(
            "autoscale-localnet-rbc-instance:{lane_id}:{height}",
        )),
        qc_mode_tag: format!("autoscale-localnet-qc-mode:{lane_id}:{height}"),
        execution_status: STATUS_RECOVERED.to_owned(),
        executable_payload_available: true,
        validator_count: 4,
        min_quorum: 3,
        prepare_qc_signer_count: prepare_signers,
        commit_qc_signer_count: commit_signers,
    }
}

fn block_with_execution(
    lane_id: u32,
    height: u64,
    execution_status: &str,
    executable_payload_available: bool,
) -> CommittedLaneBlockSnapshot {
    let mut block = certified_lane_block_status(lane_id, height, 3, 3);
    block.execution_status = execution_status.to_owned();
    block.executable_payload_available = executable_payload_available;
    block
}

fn status_with_block(
    lane_id: u32,
    height: u64,
    prepare_signers: u32,
    commit_signers: u32,
) -> PeerStatusSnapshot {
    PeerStatusSnapshot {
        committed_lane_blocks: vec![certified_lane_block_status(
            lane_id,
            height,
            prepare_signers,
            commit_signers,
        )],
        commit_signatures_required: 3,
        commit_qc_validator_set_len: 4,
        ..PeerStatusSnapshot::default()
    }
}

#[test]
fn committed_lane_block_status_counts_as_expansion_only_after_qc_quorum() {
    let certified = quorum_snapshot(status_with_block(1, 1, 3, 3));
    assert!(lane_expanded(&certified, None, 1, 3));

    let under_quorum_prepare = quorum_snapshot(status_with_block(1, 1, 2, 3));
    assert!(
        !lane_expanded(&under_quorum_prepare, None, 1, 3),
        "prepare under-quorum committed lane-block status must not fake expansion"
    );

    let under_quorum_commit = quorum_snapshot(status_with_block(1, 1, 3, 2));
    assert!(
        !lane_expanded(&under_quorum_commit, None, 1, 3),
        "commit under-quorum committed lane-block status must not fake expansion"
    );

    let mut wrong_dataspace = quorum_snapshot(status_with_block(1, 1, 3, 3));
    for peer in wrong_dataspace.iter_mut().take(3) {
        peer.committed_lane_blocks
            .first_mut()
            .expect("committed lane-block fixture")
            .dataspace_id = 42;
    }
    assert!(
        committed_block(&wrong_dataspace[0], 1).is_none(),
        "wrong-dataspace committed lane-block status must not match the default autoscale route"
    );
    assert!(
        !lane_expanded(&wrong_dataspace, None, 1, 3),
        "wrong-dataspace committed lane-block status must not fake expansion"
    );
}

#[test]
fn direct_applied_committed_lane_block_count_requires_direct_status_and_qc() {
    let direct = block_with_execution(1, 2, STATUS_DIRECT_APPLIED, true);
    let canonical = block_with_execution(1, 2, STATUS_CANONICAL_APPLIED, true);
    let forged_direct = block_with_execution(1, 2, STATUS_DIRECT_APPLIED, false);
    let mut under_quorum_direct = block_with_execution(1, 3, STATUS_DIRECT_APPLIED, true);
    under_quorum_direct.commit_qc_signer_count = 2;
    let wrong_lane_direct = block_with_execution(2, 2, STATUS_DIRECT_APPLIED, true);

    let snapshot = vec![
        with_committed_lane_blocks(PeerStatusSnapshot::default(), vec![direct.clone()]),
        with_committed_lane_blocks(PeerStatusSnapshot::default(), vec![canonical]),
        with_committed_lane_blocks(
            PeerStatusSnapshot::default(),
            vec![forged_direct, under_quorum_direct],
        ),
        with_committed_lane_blocks(
            PeerStatusSnapshot::default(),
            vec![wrong_lane_direct, direct],
        ),
    ];

    assert_eq!(
        direct_applied_block_peer_count(&snapshot, 1),
        2,
        "only certified direct-applied lane-block receipts for the observed lane should count"
    );
    assert!(
        direct_applied_block(&snapshot[0], 1).is_some(),
        "certified direct application should be observable as direct evidence"
    );
    assert!(
        direct_applied_block(&snapshot[1], 1).is_none(),
        "canonical application receipts must not inflate direct-execution evidence"
    );
    assert!(
        direct_applied_block(&snapshot[2], 1).is_none(),
        "forged availability and under-quorum direct statuses must fail closed"
    );
}

#[test]
fn committed_lane_block_status_rejects_ambiguous_latest_rows() {
    let certified_a = certified_lane_block_status(1, 2, 3, 3);
    let stale = certified_lane_block_status(1, 1, 3, 3);
    for field in [
        "commit-signer",
        "descriptor-hash",
        "proposal-hash",
        "subject-hash",
        "payload-ownership-hash",
        "rbc-instance-hash",
        "qc-mode",
    ] {
        let mut rows = vec![
            certified_a.clone(),
            drift_committed_block(certified_a.clone(), field),
        ];
        if field == "commit-signer" {
            rows.insert(0, stale.clone());
        }
        let conflicting_peer = with_committed_lane_blocks(PeerStatusSnapshot::default(), rows);
        assert!(
            committed_block(&conflicting_peer, 1).is_none(),
            "same-height committed lane-block rows with {field} drift must fail closed",
        );
        let conflicting_snapshot = quorum_snapshot(conflicting_peer);
        assert!(
            !lane_expanded(&conflicting_snapshot, None, 1, 3),
            "{field} drift must not fake autoscale expansion",
        );
    }

    let exact_duplicate_peer = with_committed_lane_blocks(
        PeerStatusSnapshot::default(),
        vec![certified_a.clone(), certified_a],
    );
    assert!(
        committed_block(&exact_duplicate_peer, 1).is_some(),
        "exact duplicate status rows should remain idempotent"
    );
    let exact_duplicate_snapshot = quorum_snapshot(exact_duplicate_peer);
    assert!(
        lane_expanded(&exact_duplicate_snapshot, None, 1, 3),
        "exact duplicate committed lane-block rows should not hide valid expansion evidence"
    );

    let direct_a = block_with_execution(1, 3, STATUS_DIRECT_APPLIED, true);
    let mut direct_b = block_with_execution(1, 3, STATUS_DIRECT_APPLIED, true);
    direct_b.commit_qc_signer_count = 4;
    let direct_conflicting_peer =
        with_committed_lane_blocks(PeerStatusSnapshot::default(), vec![direct_a, direct_b]);
    assert!(
        direct_applied_block(&direct_conflicting_peer, 1).is_none(),
        "conflicting same-height direct-applied rows must fail closed"
    );
    let direct_conflicting_snapshot = quorum_snapshot(direct_conflicting_peer);
    assert_eq!(
        direct_applied_block_peer_count(&direct_conflicting_snapshot, 1,),
        0,
        "ambiguous direct-applied rows must not inflate direct-execution evidence"
    );

    let mut wrong_dataspace_direct = block_with_execution(1, 4, STATUS_DIRECT_APPLIED, true);
    wrong_dataspace_direct.dataspace_id = 99;
    let wrong_dataspace_peer =
        with_committed_lane_blocks(PeerStatusSnapshot::default(), vec![wrong_dataspace_direct]);
    assert!(
        direct_applied_block(&wrong_dataspace_peer, 1).is_none(),
        "wrong-dataspace direct-applied rows must not inflate direct-execution evidence"
    );
}

#[test]
fn committed_lane_block_status_rejects_conflict_and_unknown_execution_states() {
    let allowed = [
        (STATUS_AWAITING_PAYLOAD, false),
        (STATUS_AWAITING_EXECUTOR, true),
        (STATUS_RECOVERED, true),
        (STATUS_PREFLIGHTED, true),
        (STATUS_CANONICAL_APPLIED, true),
        (STATUS_DIRECT_APPLIED, true),
    ];
    for (execution_status, executable_payload_available) in allowed {
        let block = block_with_execution(1, 1, execution_status, executable_payload_available);
        assert!(
            block_is_certified(&block),
            "{execution_status} with matching availability should count as certified progress"
        );
    }

    let rejected = [
        (STATUS_RECEIPT_CONFLICT, false, "receipt/preflight conflict"),
        (STATUS_PREFLIGHT_REJECTED, true, "preflight rejection"),
        (STATUS_AWAITING_PREDECESSOR, false, "predecessor block"),
        (
            STATUS_AWAITING_PREDECESSOR,
            true,
            "forged predecessor availability",
        ),
        (STATUS_DIRECT_APPLIED, false, "forged direct application"),
        ("future_unknown_state", true, "unknown state"),
        (
            STATUS_AWAITING_PAYLOAD,
            true,
            "forged awaiting availability",
        ),
        (STATUS_RECOVERED, false, "forged recovered availability"),
    ];
    for (execution_status, executable_payload_available, case) in rejected {
        let block = block_with_execution(1, 1, execution_status, executable_payload_available);
        assert!(
            !block_is_certified(&block),
            "{case} must not fake autoscale expansion progress"
        );
    }
}

#[test]
fn committed_lane_block_progress_requires_monotonic_certified_height() {
    let baseline = vec![
        status_with_block(1, 1, 3, 3),
        status_with_block(1, 1, 3, 3),
        status_with_block(1, 1, 3, 3),
        PeerStatusSnapshot::default(),
    ];
    let progressed = vec![
        status_with_block(1, 2, 3, 3),
        status_with_block(1, 2, 3, 3),
        status_with_block(1, 2, 3, 3),
        PeerStatusSnapshot::default(),
    ];
    assert!(lane_expanded(&progressed, Some(&baseline), 1, 3));

    let stale = vec![
        status_with_block(1, 1, 3, 3),
        status_with_block(1, 1, 3, 3),
        status_with_block(1, 1, 3, 3),
        PeerStatusSnapshot::default(),
    ];
    assert!(
        !lane_expanded(&stale, Some(&baseline), 1, 3),
        "same-height committed lane-block status must not fake post-baseline progress"
    );
}

fn utilization_permille_for_probe_tx(active_lanes: u64) -> u64 {
    let latency_ms = u64::try_from(super::EXPANSION_PROBE_INTERVAL.as_millis())
        .expect("probe interval milliseconds must fit into u64");
    let per_lane_target_tps = u64::try_from(super::LOCALNET_AUTOSCALE_PER_LANE_TARGET_TPS)
        .expect("localnet autoscale target must be positive");
    1_000_000_u64
        .saturating_div(latency_ms.max(1))
        .saturating_div(
            active_lanes
                .max(1)
                .saturating_mul(per_lane_target_tps)
                .max(1),
        )
}

fn ratio_permille(ratio: f64) -> u64 {
    (ratio * 1_000.0).round() as u64
}

#[test]
fn expansion_top_up_profile_is_deterministic() {
    assert_eq!(expansion_top_up_tx_count(0), 0);
    assert_eq!(expansion_top_up_tx_count(1), 0);
    assert_eq!(expansion_top_up_tx_count(3), 0);
    assert_eq!(expansion_top_up_tx_count(4), 16);
    assert_eq!(expansion_top_up_tx_count(8), 16);
    assert_eq!(expansion_top_up_tx_count(11), 0);
    assert_eq!(expansion_top_up_tx_count(12), 32);
    assert_eq!(expansion_top_up_tx_count(24), 32);
}

#[test]
fn expansion_probe_top_up_intensifies_after_storage_grace() {
    assert_eq!(
        probe_tx_count(4, false, Duration::from_secs(8), 96, false, false),
        24
    );
    assert_eq!(
        probe_tx_count(4, true, Duration::from_secs(7), 96, false, false),
        24
    );
    assert_eq!(
        probe_tx_count(1, true, Duration::from_secs(8), 96, false, false),
        96
    );
    assert_eq!(
        probe_tx_count(7, true, Duration::from_secs(15), 384, false, false),
        384
    );
}

#[test]
fn strict_expansion_probe_stops_top_up_after_storage_expands() {
    assert_eq!(
        probe_tx_count(7, true, Duration::from_secs(15), 384, true, false),
        0
    );
    assert_eq!(
        probe_tx_count(4, true, Duration::from_secs(7), 96, true, false),
        24
    );
}

#[test]
fn strict_expansion_probe_stops_top_up_after_scale_out_quorum() {
    assert_eq!(
        probe_tx_count(4, false, Duration::from_secs(1), 384, true, true),
        0
    );
    assert_eq!(
        probe_tx_count(12, true, Duration::from_secs(7), 384, true, true),
        0
    );
}

#[test]
fn expansion_probe_ready_requires_status_when_strict_status_requested() {
    for (args, expected) in [
        ((false, true, true, false), true),
        ((false, true, true, true), false),
        ((true, false, true, true), false),
        ((true, true, true, true), true),
        ((true, false, false, false), true),
    ] {
        assert_eq!(
            expansion_probe_ready(args.0, args.1, args.2, args.3),
            expected
        );
    }
}

#[test]
fn expansion_scaled_top_up_respects_strict_cycle_load() {
    assert_eq!(scaled_tx_count(4, 0), 16);
    assert_eq!(scaled_tx_count(4, 96), 24);
    assert_eq!(scaled_tx_count(12, 96), 48);
    assert_eq!(scaled_tx_count(12, 384), 192);
}

#[test]
fn load_submission_outcome_accepts_full_success() {
    assert!(validate_submission(8, 8, None).is_ok());
}

#[test]
fn load_submission_outcome_accepts_partial_success() {
    assert!(validate_submission(8, 3, Some("peer timeout")).is_ok());
}

#[test]
fn load_submission_outcome_rejects_total_failure() {
    let err = validate_submission(8, 0, Some("peer timeout"))
        .expect_err("all failed submissions must be rejected");
    assert!(
        err.to_string()
            .contains("all autoscale load submissions failed")
    );
}

#[test]
fn load_submission_outcome_accepts_zero_attempts() {
    assert!(validate_submission(0, 0, None).is_ok());
}

#[test]
fn tx_confirmation_statuses_count_as_load_activity() {
    assert!(tx_counts_as_load(&TxConfirmationStatus::Queued));
    assert!(tx_counts_as_load(&TxConfirmationStatus::Approved(None)));
    assert!(tx_counts_as_load(&TxConfirmationStatus::Committed));
    assert!(tx_counts_as_load(&TxConfirmationStatus::Applied));
    assert!(tx_counts_as_load(&TxConfirmationStatus::Rejected(None)));
    assert!(tx_counts_as_load(&TxConfirmationStatus::Expired));
}

#[test]
fn tx_confirmation_statuses_count_as_post_cycle_progress() {
    assert!(!tx_counts_as_progress(&TxConfirmationStatus::Queued));
    assert!(tx_counts_as_progress(&TxConfirmationStatus::Approved(None)));
    assert!(tx_counts_as_progress(&TxConfirmationStatus::Committed));
    assert!(tx_counts_as_progress(&TxConfirmationStatus::Applied));
    assert!(tx_counts_as_progress(&TxConfirmationStatus::Rejected(None)));
    assert!(tx_counts_as_progress(&TxConfirmationStatus::Expired));
}

#[test]
fn soak_cycle_load_profile_escalates_per_attempt() {
    assert_escalating_load_profile(soak_cycle_load_tx_count);
}

#[test]
fn autoscale_soak_duration_env_value_preserves_long_default_unless_positive_seconds() {
    for value in [None, Some(""), Some("0"), Some("not-a-number")] {
        assert_eq!(
            soak_duration_from_value(value),
            super::AUTOSCALE_SOAK_DURATION
        );
    }
    assert_eq!(
        soak_duration_from_value(Some(" 120 ")),
        Duration::from_secs(120)
    );
}

#[test]
fn single_cycle_load_profile_escalates_per_attempt() {
    assert_escalating_load_profile(single_cycle_load_tx_count);
}

#[test]
fn cooldown_clearance_runs_for_later_cycles_and_retries() {
    assert!(!should_run_cooldown_clearance(1, 1));
    assert!(should_run_cooldown_clearance(2, 1));
    assert!(!should_run_cooldown_clearance(1, 2));
    assert!(!should_run_cooldown_clearance(1, 3));
    assert!(!should_run_cooldown_clearance(2, 2));
    assert!(!should_run_cooldown_clearance(2, 3));
}

#[test]
fn localnet_probe_heartbeat_stays_below_autoscale_thresholds() {
    assert!(
        utilization_permille_for_probe_tx(1)
            < ratio_permille(super::LOCALNET_AUTOSCALE_SCALE_OUT_UTILIZATION_RATIO),
        "one probe tx must not pre-trigger scale-out before the cycle baseline"
    );
    assert!(
        utilization_permille_for_probe_tx(2)
            < ratio_permille(super::LOCALNET_AUTOSCALE_SCALE_IN_UTILIZATION_RATIO),
        "one probe tx across expanded localnet lanes must still be cold enough for scale-in"
    );
}

#[test]
fn elastic_lane_storage_progress_detects_growth_or_first_presence() {
    let baseline = storage_stats(3, 300, 123);

    assert!(storage_progressed(
        Some(storage_stats(4, 300, 123)),
        Some(baseline),
    ));
    assert!(storage_progressed(
        Some(storage_stats(3, 301, 123)),
        Some(baseline),
    ));
    assert!(storage_progressed(Some(baseline), None,));
}

#[test]
fn elastic_lane_storage_progress_rejects_metadata_only_static_or_missing_state() {
    let baseline = storage_stats(3, 300, 123);

    assert!(!storage_progressed(Some(baseline), Some(baseline),));
    assert!(
        !storage_progressed(Some(storage_stats(3, 300, 124)), Some(baseline),),
        "metadata-only timestamp movement must not satisfy elastic-lane storage progress"
    );
    assert!(!storage_progressed(None, Some(baseline)));
    assert!(!storage_progressed(None, None));
}

#[test]
fn elastic_lane_storage_progress_requires_aligned_peer_snapshots() {
    let baseline = storage_stats(1, 100, 1);
    let progressed = storage_stats(2, 120, 2);
    let current = vec![Some(progressed); super::TOTAL_PEERS];
    let aligned_baseline = vec![Some(baseline); super::TOTAL_PEERS];

    assert_eq!(
        storage_progress_peer_count(&current, &aligned_baseline),
        super::TOTAL_PEERS
    );
    assert_eq!(
        storage_progress_peer_count(&current[..3], &aligned_baseline),
        0
    );
    assert_eq!(
        storage_progress_peer_count(&current, &aligned_baseline[..3]),
        0
    );
    assert_eq!(storage_progress_peer_count(&current, &[]), 0);
}

#[test]
fn storage_lane_id_rejects_prefix_spoofed_segments() {
    assert_eq!(storage_lane_id("lane_003_elastic_lane_3"), Some(3));
    assert_eq!(storage_lane_id("lane_003_elastic3"), Some(3));
    assert!(is_elastic_storage("lane_003_elastic_lane_3", 3));
    assert!(!is_elastic_storage("lane_003_elastic3", 3));
    assert!(!is_elastic_storage("lane_003_duplicate", 3));

    assert_eq!(storage_lane_id("lane_003"), None);
    assert_eq!(storage_lane_id("lane_003_"), None);
    assert_eq!(storage_lane_id("lane_003shadow"), None);
    assert_eq!(storage_lane_id("lane_003-elastic"), None);
    assert_eq!(storage_lane_id("lane_003.0"), None);
    assert_eq!(storage_lane_id("lane_003__elastic"), None);
    assert_eq!(storage_lane_id("lane_003_elastic_"), None);
    assert_eq!(storage_lane_id("lane_03_elastic_lane_3"), None);
    assert_eq!(storage_lane_id("lane_0003_elastic_lane_3"), None);
    assert_eq!(storage_lane_id("prefix_lane_003_elastic_lane_3"), None);
}

fn transition_stats(scale_out: u64, scale_in: u64) -> AutoscaleTransitionStats {
    AutoscaleTransitionStats {
        scale_out_transitions: scale_out,
        scale_in_transitions: scale_in,
        ..AutoscaleTransitionStats::default()
    }
}

fn ambiguous_transition_stats(
    scale_out: u64,
    scale_in: u64,
    ambiguous_out: u64,
    ambiguous_in: u64,
) -> AutoscaleTransitionStats {
    AutoscaleTransitionStats {
        scale_out_transitions: scale_out,
        scale_in_transitions: scale_in,
        scale_out_ambiguous_heights: ambiguous_out,
        scale_in_ambiguous_heights: ambiguous_in,
    }
}

fn transition_log(rows: &[&str]) -> String {
    rows.join("\n")
        .replace("{out}", AUTOSCALE_SCALE_OUT_TRANSITION_LOG_MARKER)
        .replace("{in}", AUTOSCALE_SCALE_IN_TRANSITION_LOG_MARKER)
}

fn assert_transition_stats(actual: AutoscaleTransitionStats, expected: AutoscaleTransitionStats) {
    let counts = |stats: AutoscaleTransitionStats| {
        (
            stats.scale_out_transitions,
            stats.scale_in_transitions,
            stats.scale_out_ambiguous_heights,
            stats.scale_in_ambiguous_heights,
        )
    };
    assert_eq!(counts(actual), counts(expected));
}

fn assert_lane_transition_stats(log: &str, lane_id: u32, expected: AutoscaleTransitionStats) {
    assert_transition_stats(
        parse_autoscale_transition_stats_for_lane(log, lane_id),
        expected,
    );
}

fn transition_snapshot(counts: &[(u64, u64)]) -> Vec<AutoscaleTransitionStats> {
    counts
        .iter()
        .map(|&(scale_out, scale_in)| transition_stats(scale_out, scale_in))
        .collect()
}

fn assert_transition_deltas(
    current: &[AutoscaleTransitionStats],
    baseline: &[AutoscaleTransitionStats],
    expected: (usize, usize),
) {
    assert_eq!(
        (
            peers_with_scale_out_transition(current, baseline),
            peers_with_scale_in_transition(current, baseline),
        ),
        expected
    );
}

fn cycle_outcome(
    timings: (f64, f64),
    peers: (usize, usize, usize, usize),
    scale_in_required: bool,
) -> ExpandContractCycleOutcome {
    ExpandContractCycleOutcome {
        expansion_time_s: timings.0,
        contraction_time_s: timings.1,
        peers_with_scale_out_after_expansion: peers.0,
        peers_with_direct_applied_committed_lane_block_after_expansion: peers.1,
        peers_with_scale_in_after_expansion: peers.2,
        peers_with_scale_in_since_cycle_start: peers.3,
        scale_in_transition_required: scale_in_required,
    }
}

fn assert_soak_success_rejected(
    outcome: ExpandContractCycleOutcome,
    expected_error: &str,
) -> Result<()> {
    let dir = tempdir()?;
    let mut reporter = AutoscaleSoakReporter::new_for_paths(
        dir.path().join("summary.json"),
        dir.path().join("events.jsonl"),
        "strict-soak-regression",
    )?;
    let error = reporter
        .record_cycle_success(17, 1, 3, &outcome)
        .expect_err("invalid cycle must not be summarized as success");
    assert!(error.to_string().contains(expected_error));
    Ok(())
}

#[test]
fn autoscale_transition_stats_parse_log_markers() {
    let stats = parse_autoscale_transition_stats(&transition_log(&[
        "x", "{out}", "y", "{in}", "{out}", "z",
    ]));
    assert_transition_stats(stats, transition_stats(2, 1));
}

#[test]
fn lane_drain_lifecycle_log_parser_requires_exact_producer_fields() {
    let log = format!(
        "INFO height=41 lane=1 close_global_height=41 initial_merged_lane_height=7 {intent}\n\
             INFO height=42 lane=1 carrier_height=42 final_lane_block_height=9 {commitment}\n\
             INFO height=43 lane=1 active_lanes=2 autoscale_capacity_lanes=2 in_latency_ratio_permille=0 in_utilization_p95_permille=0 {retirement}\n\
             INFO height=99 lane=1 close_global_height=98 initial_merged_lane_height=7 {intent}\n\
             INFO height=99 height=100 lane=1 carrier_height=99 final_lane_block_height=9 {commitment}\n\
             INFO detail=\"height=2 lane=1 close_global_height=2 initial_merged_lane_height=0 {intent}\"\n\
             INFO height=44 lane=2 close_global_height=44 initial_merged_lane_height=0 {intent}",
        intent = AUTOSCALE_DRAIN_INTENT_LOG_MARKER,
        commitment = AUTOSCALE_DRAIN_COMMITMENT_LOG_MARKER,
        retirement = AUTOSCALE_SCALE_IN_TRANSITION_LOG_MARKER,
    );

    let evidence = parse_lane_drain_lifecycle_log_evidence(&log, 1);
    assert_eq!(
        evidence.intents,
        BTreeSet::from([LaneDrainIntentLogEvidence {
            height: 41,
            close_global_height: 41,
            initial_merged_lane_height: 7,
        }])
    );
    assert_eq!(
        evidence.commitments,
        BTreeSet::from([LaneDrainCommitmentLogEvidence {
            height: 42,
            carrier_height: 42,
            final_lane_block_height: 9,
        }])
    );
    assert_eq!(evidence.retirement_heights, BTreeSet::from([43]));
}

#[test]
fn lane_drain_lifecycle_order_rejects_same_carrier_retirement() {
    let intent = LaneDrainIntentLogEvidence {
        height: 41,
        close_global_height: 41,
        initial_merged_lane_height: 7,
    };
    let commitment = LaneDrainCommitmentLogEvidence {
        height: 42,
        carrier_height: 42,
        final_lane_block_height: 9,
    };

    assert!(validate_drain_order(intent, commitment, 43).is_ok());
    assert!(validate_drain_order(intent, commitment, 42).is_err());
    assert!(
        validate_drain_order(
            intent,
            LaneDrainCommitmentLogEvidence {
                height: 41,
                carrier_height: 41,
                final_lane_block_height: 9,
            },
            42,
        )
        .is_err()
    );
}

#[test]
fn autoscale_transition_stats_parse_lane_specific_log_markers() {
    let log = transition_log(&[
        "INFO \u{1b}[32mheight\u{1b}[0m=2 \u{1b}[32mlane\u{1b}[0m=3 active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=3 lane=3; active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=4 active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        r#"{"height":4,"lane":3,"active_lanes":3,"autoscale_capacity_lanes":3,"out_latency_ratio_permille":1200,"out_utilization_p95_permille":700,"message":"{out}"}"#,
        "height: 5 lane: 3 active_lanes: 3 autoscale_capacity_lanes: 3 in_latency_ratio_permille: 700 in_utilization_p95_permille: 20 {in}",
        "lane=3 {out}",
        "height=2 lane=3 active_lanes=3 {out}",
        "height=2 lane=3 autoscale_capacity_lanes=1 {out}",
        "height=2 lane=3 active_lanes=3 autoscale_capacity_lanes=3 in_latency_ratio_permille=700 in_utilization_p95_permille=20 {out}",
        "height=2 lane=3 active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {in}",
        "target_lane=3 height=2 active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "target-lane=3 height=2 active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "height=2 lane=03 active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "height=2 lane=3shadow active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "height=2 lane=3_extra active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "height=2 lane=3.0 active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "height=2 lane=3-ghost active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "height=2 lane=30 active_lanes=3 autoscale_capacity_lanes=3 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
    ]);

    for (lane_id, expected) in [(3, (3, 1)), (4, (1, 0)), (1, (0, 0))] {
        assert_lane_transition_stats(&log, lane_id, transition_stats(expected.0, expected.1));
    }
}

#[test]
fn autoscale_transition_stats_parse_tracing_target_log_markers() {
    let log = transition_log(&[
        "  \u{1b}[2m2026-06-30T14:07:21.764405Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[1;32miroha_core::state\u{1b}[0m\u{1b}[32m: \u{1b}[32m{out}, \u{1b}[1;32mheight\u{1b}[0m\u{1b}[32m: 3, \u{1b}[1;32mlane\u{1b}[0m\u{1b}[32m: 3, \u{1b}[1;32mactive_lanes\u{1b}[0m\u{1b}[32m: 3, \u{1b}[1;32mautoscale_capacity_lanes\u{1b}[0m\u{1b}[32m: 3, \u{1b}[1;32mout_latency_ratio_permille\u{1b}[0m\u{1b}[32m: 189, \u{1b}[1;32mout_utilization_p95_permille\u{1b}[0m\u{1b}[32m: 284\u{1b}[0m",
        "2026-06-30T14:07:23.860632Z WARN iroha_core::state: {in}, height: 9, lane: 3, active_lanes: 4, autoscale_capacity_lanes: 4, in_latency_ratio_permille: 700, in_utilization_p95_permille: 20",
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(1, 1));
}

#[test]
fn autoscale_transition_stats_reject_mismatched_capacity_fields() {
    let log = transition_log(&[
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=1 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        r#"INFO {"height":2,"lane":3,"active_lanes":4,"autoscale_capacity_lanes":1,"in_latency_ratio_permille":600,"in_utilization_p95_permille":20,"message":"{in}"}"#,
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 in_latency_ratio_permille=600 in_utilization_p95_permille=20 {in}",
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(1, 1));
}

#[test]
fn autoscale_transition_stats_reject_zero_capacity_fields() {
    let log = transition_log(&[
        "INFO height=2 lane=3 active_lanes=0 autoscale_capacity_lanes=0 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        r#"INFO {"height":2,"lane":3,"active_lanes":0,"autoscale_capacity_lanes":0,"in_latency_ratio_permille":600,"in_utilization_p95_permille":20,"message":"{in}"}"#,
        "INFO height=2 lane=3 active_lanes=1 autoscale_capacity_lanes=1 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=1 autoscale_capacity_lanes=1 in_latency_ratio_permille=600 in_utilization_p95_permille=20 {in}",
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(1, 1));
}

#[test]
fn autoscale_transition_stats_reject_keyed_tracing_target_spoofing() {
    let log = transition_log(&[
        "INFO details: iroha_core::state: {out}, height: 3, lane: 3, active_lanes: 3, autoscale_capacity_lanes: 3, out_latency_ratio_permille: 189, out_utilization_p95_permille: 284",
        "INFO detail=iroha_core::state: {out}, height: 3, lane: 3, active_lanes: 3, autoscale_capacity_lanes: 3, out_latency_ratio_permille: 189, out_utilization_p95_permille: 284",
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(0, 0));
}

#[test]
fn autoscale_transition_stats_reject_ambiguous_lane_fields() {
    let log = transition_log(&[
        "INFO height=2 lane=3 lane=4 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=4, lane=3 active_lanes=4 autoscale_capacity_lanes=4 in_latency_ratio_permille=600 in_utilization_p95_permille=20 {in}",
        r#"INFO {"height":2,"lane":4,"active_lanes":4,"autoscale_capacity_lanes":1,"out_latency_ratio_permille":1200,"out_utilization_p95_permille":700} stale lane=3 {out}"#,
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
    ]);
    for (lane_id, expected) in [(3, (1, 0)), (4, (0, 0))] {
        assert_lane_transition_stats(&log, lane_id, transition_stats(expected.0, expected.1));
    }
}

#[test]
fn autoscale_transition_stats_reject_duplicate_producer_fields() {
    let log = transition_log(&[
        "INFO height=2 height=3 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 active_lanes=5 autoscale_capacity_lanes=1 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 autoscale_capacity_lanes=2 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 in_latency_ratio_permille=600 in_utilization_p95_permille=20 in_utilization_p95_permille=20 {in}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(1, 0));
}

#[test]
fn autoscale_transition_stats_deduplicates_same_height_and_rejects_conflicts() {
    const OUT_10: &str = "INFO height=10 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}";
    let baseline_log = transition_log(&[OUT_10]);
    let duplicate_current_log = transition_log(&[OUT_10, OUT_10]);
    let conflicting_current_log = transition_log(&[
        OUT_10,
        OUT_10,
        "INFO height=10 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1300 out_utilization_p95_permille=700 {out}",
        "INFO height=12 lane=3 active_lanes=4 autoscale_capacity_lanes=4 in_latency_ratio_permille=600 in_utilization_p95_permille=20 {in}",
        "INFO height=12 lane=3 active_lanes=4 autoscale_capacity_lanes=4 in_latency_ratio_permille=600 in_utilization_p95_permille=21 {in}",
        "INFO height=13 lane=3 active_lanes=4 autoscale_capacity_lanes=4 in_latency_ratio_permille=600 in_utilization_p95_permille=20 {in}",
    ]);
    let progressed_current_log = transition_log(&[
        OUT_10,
        OUT_10,
        "INFO height=11 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
    ]);
    let [
        baseline,
        duplicate_current,
        conflicting_current,
        progressed_current,
    ] = [
        baseline_log,
        duplicate_current_log,
        conflicting_current_log,
        progressed_current_log,
    ]
    .map(|log| parse_autoscale_transition_stats_for_lane(&log, 3));

    for (actual, expected) in [
        (baseline, transition_stats(1, 0)),
        (duplicate_current, transition_stats(1, 0)),
        (conflicting_current, ambiguous_transition_stats(0, 1, 1, 1)),
        (progressed_current, transition_stats(2, 0)),
    ] {
        assert_transition_stats(actual, expected);
    }

    let duplicate_snapshot = vec![duplicate_current; 4];
    let baseline_snapshot = vec![baseline; 4];
    assert!(
        !scale_out_quorum(&duplicate_snapshot, &baseline_snapshot, 3,),
        "same-height duplicate rows must not manufacture fresh scale-out quorum"
    );

    let partial_progressed_snapshot = vec![progressed_current; 3];
    assert!(!scale_out_quorum(
        &partial_progressed_snapshot,
        &baseline_snapshot,
        3,
    ));
    assert_eq!(
        peers_with_scale_out_transition(&partial_progressed_snapshot, &baseline_snapshot),
        0,
        "transition deltas must fail closed when current and baseline peer counts differ"
    );

    let progressed_snapshot = vec![progressed_current; 4];
    assert!(scale_out_quorum(
        &progressed_snapshot,
        &baseline_snapshot,
        3,
    ));
    assert_eq!(
        peers_with_scale_out_transition(&progressed_snapshot, &baseline_snapshot[..3]),
        0,
        "transition deltas must fail closed when baseline peer rows are missing"
    );
    let scale_in_progressed = vec![transition_stats(0, 1); 4];
    assert_transition_deltas(&scale_in_progressed, &baseline_snapshot, (0, 4));
    assert_transition_deltas(&scale_in_progressed, &baseline_snapshot[..3], (0, 0));
    assert_transition_deltas(
        &vec![transition_stats(2, 2); 3],
        &vec![ambiguous_transition_stats(1, 1, 1, 1); 3],
        (0, 0),
    );
    assert_transition_deltas(
        &vec![ambiguous_transition_stats(2, 2, 1, 1); 3],
        &vec![transition_stats(1, 1); 3],
        (0, 0),
    );
}

#[test]
fn autoscale_transition_stats_reject_malformed_duplicate_producer_fields() {
    let log = transition_log(&[
        "INFO height=2 height=bogus lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 lane=bogus active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 active_lanes=bogus autoscale_capacity_lanes=1 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 autoscale_capacity_lanes=bogus out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_latency_ratio_permille=bogus out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 out_utilization_p95_permille=bogus {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 in_latency_ratio_permille=600 in_utilization_p95_permille=20 in_utilization_p95_permille=bogus {in}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(1, 0));
}

#[test]
fn autoscale_transition_stats_reject_non_ascii_or_control_numeric_separators() {
    let log = transition_log(&[
        "INFO height=2 lane=\u{00a0}3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3\u{00a0} active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200\u{2007} out_utilization_p95_permille=700 {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700\u{1f} {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(1, 0));
}

#[test]
fn autoscale_transition_stats_reject_quoted_detail_field_spoofing() {
    let log = transition_log(&[
        r#"INFO detail="height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}""#,
        r#"INFO message="{out}" detail="height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700""#,
        r#"INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 detail="{out}""#,
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 detail={out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 detail: {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 detail=( {out} )",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 detail=[ {out} ]",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 notmessage={out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 notmessage: {out}",
        r#"INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 message="{out} forged""#,
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}-forged",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        r#"{"height":3,"lane":3,"active_lanes":4,"autoscale_capacity_lanes":4,"out_latency_ratio_permille":1200,"out_utilization_p95_permille":700,"message":"{out}"}"#,
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(2, 0));
}

#[test]
fn autoscale_transition_stats_reject_keyed_container_field_spoofing() {
    let log = transition_log(&[
        "INFO detail=[height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700] {out}",
        "INFO detail=(height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700) {out}",
        "INFO detail={height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700} {out}",
        r#"INFO detail='height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700' message="{out}""#,
        r#"INFO message="{out}" detail=[height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700]"#,
        "INFO payload: [height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700] {out}",
        "INFO height=2 lane=3 active_lanes=4 autoscale_capacity_lanes=4 out_latency_ratio_permille=1200 out_utilization_p95_permille=700 {out}",
        r#"{"height":3,"lane":3,"active_lanes":4,"autoscale_capacity_lanes":4,"out_latency_ratio_permille":1200,"out_utilization_p95_permille":700,"message":"{out}"}"#,
    ]);
    assert_lane_transition_stats(&log, 3, transition_stats(2, 0));
}

#[test]
fn autoscale_transition_delta_uses_peer_baseline() {
    let baseline = transition_snapshot(&[(1, 0), (2, 3), (0, 0)]);
    let current = transition_snapshot(&[(2, 0), (2, 4), (1, 1)]);
    assert_transition_deltas(&current, &baseline, (2, 2));
}

#[test]
fn autoscale_transition_delta_rejects_rollbacks_and_missing_current_peers() {
    let baseline = transition_snapshot(&[(3, 3), (2, 2), (1, 1), (1, 1)]);
    let current = transition_snapshot(&[(2, 4), (3, 1)]);
    assert_transition_deltas(&current, &baseline, (0, 0));
}

#[test]
fn autoscale_transition_delta_rejects_missing_baseline_peers() {
    let baseline = transition_snapshot(&[(1, 1); 2]);
    let current = transition_snapshot(&[(2, 2), (2, 2), (99, 99), (99, 99)]);
    assert_transition_deltas(&current, &baseline, (0, 0));
    assert!(!scale_out_quorum(&current, &baseline, 3));
}

#[test]
fn strict_scale_in_quorum_passes_with_post_expansion_transitions() {
    let baseline_since_cycle_start = vec![AutoscaleTransitionStats::default(); 4];
    let baseline_after_expansion = transition_snapshot(&[(1, 1), (1, 1), (1, 0), (1, 0)]);
    let current = transition_snapshot(&[(1, 2), (1, 2), (1, 1), (1, 0)]);
    let (after_expansion, since_cycle_start) = scale_in_transition_counts(
        &current,
        &baseline_after_expansion,
        Some(&baseline_since_cycle_start),
    );
    assert_eq!(after_expansion, 3);
    assert_eq!(since_cycle_start, Some(3));
    assert!(after_expansion >= 3);
}
