//! Canonical concrete values shared by the wire generator and its authority test.

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    ChainId,
    block::consensus_v2::{
        BlockSubject, ConsensusMode, ConsensusRound, DataAvailabilityLayout, DualQuorum,
        ExecutionCommitment, GlobalPhase, HeightContext, MergeCarrierCommitmentV1,
        NATIVE_AMX_APPLICATION_MANIFEST_VERSION, PROTOCOL_VERSION, PayloadEncoding,
        QuorumCertificate, SumeragiV2BodyState, SumeragiV2HeightContextStatus,
        SumeragiV2IgnoreCount, SumeragiV2IgnoreReason, SumeragiV2LivenessBlocker,
        SumeragiV2LivenessStatus, SumeragiV2LocalWorkStage, SumeragiV2OutboundIntentKind,
        SumeragiV2OutboundIntentStage, SumeragiV2OutboundIntentStatus,
        SumeragiV2ProgressTransition, SumeragiV2ProgressTransitionStatus, SumeragiV2QueueKind,
        SumeragiV2QueueStatus, SumeragiV2Status, SumeragiV2StatusPhase,
        SumeragiV2TimeoutQuorumStatus, SumeragiV2VoteQuorumStatus, SumeragiV2WorkStatus,
        TimeoutCertificate, ValidatorPower, native_amx_application_manifest_empty_root,
    },
    merge::MergeLedgerEntry,
    peer::PeerId,
};

pub(super) fn peer(seed: u8) -> PeerId {
    let key_pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("deterministic Ed25519 fixture seed is valid");
    PeerId::new(key_pair.public_key().clone())
}

pub(super) fn context() -> HeightContext {
    let mut peers = (1..=4).map(peer).collect::<Vec<_>>();
    peers.sort();
    let roster = peers
        .into_iter()
        .map(|validator| ValidatorPower {
            validator,
            power: 1,
        })
        .collect::<Vec<_>>();
    HeightContext {
        chain_id: ChainId::from("sumeragi-v2-test"),
        protocol_version: PROTOCOL_VERSION,
        height: 1,
        epoch: 2,
        epoch_end_height: 100,
        next_epoch_snapshot: None,
        mode: ConsensusMode::Npos,
        parent_commit_qc: None,
        snapshot_bootstrap: None,
        quorum: DualQuorum::from_roster(&roster).expect("four-validator roster is valid"),
        roster,
        nexus_amx_context_hash: Hash::new(b"nexus amx context"),
        execution_policy_hash: Hash::new(b"test execution policy"),
        da_layout: DataAvailabilityLayout {
            encoding: PayloadEncoding::Plain,
            chunk_size_bytes: 4,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 1024,
            max_chunk_count: 256,
        },
        leader_seed: [0xa5; 32],
    }
}

pub(super) fn round(context: &HeightContext, view: u64) -> ConsensusRound {
    ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view,
    }
}

pub(super) fn subject(seed: u8) -> BlockSubject {
    BlockSubject {
        parent_block_hash: Some(HashOf::from_untyped_unchecked(Hash::new([seed, 0]))),
        block_hash: HashOf::from_untyped_unchecked(Hash::new([seed, 1])),
        payload_hash: Hash::new([seed, 2]),
    }
}

fn execution_commitment(seed: u8) -> ExecutionCommitment {
    ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new([seed, 3]),
        Hash::new([seed, 4]),
        Hash::new([seed, 5]),
        1,
        Hash::new([seed, 6]),
    )
}

pub(super) fn qc(context: &HeightContext, view: u64, phase: GlobalPhase) -> QuorumCertificate {
    let seed = u8::try_from(view + 1).expect("fixture views fit in u8");
    QuorumCertificate {
        round: round(context, view),
        proposal_round: round(context, view),
        phase,
        subject: subject(seed),
        execution_commitment: execution_commitment(seed),
        signers: vec![0, 1, 2],
        aggregate_signature: vec![0x5a; 48],
    }
}

fn merge_carrier_entry_hash() -> HashOf<MergeLedgerEntry> {
    HashOf::from_untyped_unchecked(Hash::new(b"sumeragi-v2-v4-merge-carrier-fixture"))
}

fn merge_carrier_execution_commitment(seed: u8) -> ExecutionCommitment {
    ExecutionCommitment::new_with_native_amx_application_manifest_and_merge_carrier(
        Hash::new([seed, 3]),
        Hash::new([seed, 4]),
        Hash::new([seed, 5]),
        None,
        0,
        NATIVE_AMX_APPLICATION_MANIFEST_VERSION,
        native_amx_application_manifest_empty_root(),
        0,
        Some(MergeCarrierCommitmentV1::new(merge_carrier_entry_hash())),
        1,
        Hash::new([seed, 6]),
    )
    .expect("canonical merge-carrier fixture execution commitment")
}

pub(super) fn merge_carrier_qc(context: &HeightContext) -> QuorumCertificate {
    let mut certificate = qc(context, 4, GlobalPhase::Prepare);
    certificate.execution_commitment = merge_carrier_execution_commitment(5);
    certificate
}

pub(super) fn status(
    context: &HeightContext,
    prepare: &QuorumCertificate,
    timeout: &TimeoutCertificate,
) -> SumeragiV2Status {
    SumeragiV2Status {
        protocol_version: PROTOCOL_VERSION,
        node_fingerprint: Hash::new(b"node"),
        build_fingerprint: Hash::new(b"build"),
        config_fingerprint: Hash::new(b"config"),
        restart_required: false,
        height_context_id: context.id(),
        height: context.height,
        view: 3,
        phase: SumeragiV2StatusPhase::Commit,
        leader: 2,
        locked_prepare_qc: Some(prepare.as_ref()),
        highest_prepare_qc: Some(prepare.as_ref()),
        last_timeout_certificate: Some(timeout.as_ref()),
        body_state: SumeragiV2BodyState::Validated,
        pending_persistence_id: Some(17),
        last_committed_height: context.height - 1,
        last_committed_subject: None,
        height_context: SumeragiV2HeightContextStatus {
            epoch: context.epoch,
            epoch_end_height: context.epoch_end_height,
            mode: context.mode,
            epoch_seed: context.leader_seed,
            validator_count: u32::try_from(context.roster.len())
                .expect("fixture roster length fits in u32"),
            quorum: context.quorum,
        },
        last_commit_qc: None,
        liveness: SumeragiV2LivenessStatus {
            generation: 3,
            prepare_quorums: vec![SumeragiV2VoteQuorumStatus {
                round: prepare.round,
                proposal_round: prepare.proposal_round,
                subject: prepare.subject,
                execution_commitment: prepare.execution_commitment,
                signer_count: 2,
                signed_power: 2,
                min_signers: context.quorum.min_signers,
                total_power: context.quorum.total_power,
            }],
            commit_quorums: vec![SumeragiV2VoteQuorumStatus {
                round: round(context, 3),
                proposal_round: round(context, 3),
                subject: prepare.subject,
                execution_commitment: prepare.execution_commitment,
                signer_count: 1,
                signed_power: 1,
                min_signers: context.quorum.min_signers,
                total_power: context.quorum.total_power,
            }],
            timeout_quorums: vec![SumeragiV2TimeoutQuorumStatus {
                round: timeout.round,
                signer_count: 3,
                signed_power: 3,
                min_signers: context.quorum.min_signers,
                total_power: context.quorum.total_power,
                certificate_formed: true,
            }],
            outbound_intents: vec![SumeragiV2OutboundIntentStatus {
                kind: SumeragiV2OutboundIntentKind::CommitVote,
                round: round(context, 3),
                proposal_round: Some(round(context, 3)),
                subject: Some(prepare.subject),
                execution_commitment: Some(prepare.execution_commitment),
                stage: SumeragiV2OutboundIntentStage::Sent,
            }],
            work: SumeragiV2WorkStatus {
                candidate: SumeragiV2LocalWorkStage::Complete,
                body_recovery: SumeragiV2LocalWorkStage::Complete,
                body_store: SumeragiV2LocalWorkStage::Complete,
                validation: SumeragiV2LocalWorkStage::Complete,
                application: SumeragiV2LocalWorkStage::Idle,
                successor_height: SumeragiV2LocalWorkStage::Idle,
            },
            queues: vec![SumeragiV2QueueStatus {
                queue: SumeragiV2QueueKind::EffectDispatch,
                depth: 1,
                capacity: 4,
                oldest_age_ms: Some(17),
                service_debt: 2,
            }],
            last_progress: Some(SumeragiV2ProgressTransitionStatus {
                generation: 3,
                round: prepare.round,
                transition: SumeragiV2ProgressTransition::LockInstalled,
                age_ms: 19,
            }),
            no_progress_age_ms: 19,
            blocker: Some(SumeragiV2LivenessBlocker::LocalControlPending),
            ignore_counts: vec![
                SumeragiV2IgnoreCount {
                    reason: SumeragiV2IgnoreReason::Duplicate,
                    count: 2,
                },
                SumeragiV2IgnoreCount {
                    reason: SumeragiV2IgnoreReason::IrrelevantView,
                    count: 1,
                },
            ],
        },
    }
}
