use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU16, NonZeroU32, NonZeroU64},
    path::PathBuf,
    str::FromStr,
    sync::Arc,
    time::Duration,
};

use crate::{queue as test_queue, settlement as test_settlement, sumeragi::network_topology};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PrivateKey, Signature, SignatureOf};
use iroha_data_model::{
    Registrable,
    block::{consensus::SumeragiLanePayloadOwnership, error::BlockRejectionReason as Reason},
    consensus::{
        ConsensusKeyId, ConsensusKeyRecord, ConsensusKeyRole, ConsensusKeyStatus,
        NposConsensusEffects, NposMarkVrfPenaltiesAppliedAction, NposPenaltyAction, VrfEpochRecord,
        VrfLateRevealRecord, VrfParticipantRecord,
    },
    da::{
        commitment::{DaCommitmentBundle, DaCommitmentRecord, DaProofScheme, RetentionClass},
        pin_intent::{DaPinIntent, DaPinIntentBundle},
        types::{BlobDigest, StorageTicketId},
    },
    domain::DomainId,
    isi::{InstructionBox, Log, error::Mismatch},
    merge::MergeQuorumCertificate,
    metadata::Metadata,
    nexus::{DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, LaneCatalog, LaneConfig, LaneId},
    parameter::{Parameter, Parameters, system::SumeragiNposParameters},
    prelude::{Account, Domain, PeerId, Register},
    soracloud::{
        SORA_STATE_BINDING_VERSION_V1, SoraCapabilityPolicyV1, SoraCertifiedResponsePolicyV1,
        SoraContainerManifestRefV1, SoraContainerManifestV1, SoraContainerRuntimeV1,
        SoraDeploymentBundleV1, SoraLifecycleHooksV1, SoraMailboxContractV1, SoraNetworkPolicyV1,
        SoraResourceLimitsV1, SoraRolloutPolicyV1, SoraRuntimeReceiptV1,
        SoraServiceDeploymentStateV1, SoraServiceHandlerClassV1, SoraServiceHandlerV1,
        SoraServiceLifecycleActionV1, SoraServiceMailboxMessageV1, SoraServiceManifestV1,
        SoraServiceRuntimeStateV1, SoraStateBindingV1, SoraStateEncryptionV1,
        SoraStateMutabilityV1, SoraStateMutationOperationV1,
    },
    sorafs::pin_registry::ManifestDigest,
    transaction::{
        Executable, IvmBytecode, IvmProved, SignedTransaction, TransactionBuilder,
        error::TransactionLimitError,
    },
    trigger::DataTriggerSequence,
};
use iroha_data_model::{
    block::{consensus as dm_consensus, consensus_v2 as dm_consensus_v2},
    nexus as dm_nexus, transaction as dm_transaction,
};
use iroha_logger::Level;
use iroha_primitives::time::TimeSource;
use iroha_schema::Ident;
use iroha_test_samples::{
    ALICE_ID, SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR, gen_account_in,
};
use mv::cell::Cell;
use mv::storage::StorageReadOnly;
use nonzero_ext::nonzero;

use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    soracloud_runtime::{
        SoracloudApartmentExecutionRequest, SoracloudApartmentExecutionResult,
        SoracloudDeterministicStateMutation, SoracloudLocalReadRequest, SoracloudLocalReadResponse,
        SoracloudRuntime, SoracloudRuntimeExecutionError, SoracloudRuntimeExecutionErrorKind,
        SoracloudRuntimeReadHandle, SoracloudRuntimeSnapshot,
    },
    state::{State, World},
    sumeragi::network_topology::{Topology, test_topology_with_keys},
    tx::AcceptedTransaction,
};

fn test_state(world: World) -> State {
    State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

#[test]
fn autonomous_merge_carrier_content_gate_accepts_only_exact_empty_carrier() {
    ValidBlock::validate_autonomous_merge_carrier_content(AutonomousMergeCarrierContent::default())
        .expect("exact empty autonomous execution carrier is admissible");

    let incompatible = [
        (
            "ordinary entrypoint",
            AutonomousMergeCarrierContent {
                ordinary_entrypoints: 1,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
        (
            "external context",
            AutonomousMergeCarrierContent {
                external_contexts: 1,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
        (
            "DA",
            AutonomousMergeCarrierContent {
                has_da: true,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
        (
            "NPoS",
            AutonomousMergeCarrierContent {
                has_npos: true,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
        (
            "AXT envelope",
            AutonomousMergeCarrierContent {
                has_axt_envelopes: true,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
        (
            "AXT snapshot drift",
            AutonomousMergeCarrierContent {
                axt_snapshot_mismatch: true,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
        (
            "autonomous lane payload",
            AutonomousMergeCarrierContent {
                autonomous_lane_payloads: 1,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
        (
            "lane payload ownership",
            AutonomousMergeCarrierContent {
                lane_payload_ownerships: 1,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
        (
            "Native participant frontier",
            AutonomousMergeCarrierContent {
                has_native_participant_frontiers: true,
                ..AutonomousMergeCarrierContent::default()
            },
        ),
    ];
    for (label, content) in incompatible {
        assert!(
            matches!(
                ValidBlock::validate_autonomous_merge_carrier_content(content),
                Err(BlockValidationError::ExecutionContextInvalid(_))
            ),
            "{label} must be rejected before voting"
        );
    }
}

fn checked_block_signature(
    private_key: &PrivateKey,
    block_hash: HashOf<BlockHeader>,
) -> SignatureOf<BlockHeader> {
    SignatureOf::try_from_hash(private_key, block_hash).expect("test block signing should succeed")
}

fn checked_seeded_keypair(seed: &[u8], algorithm: Algorithm) -> KeyPair {
    KeyPair::try_from_seed(seed.to_vec(), algorithm)
        .expect("test block seeded keypair should be valid")
}

fn bls_keypairs(count: usize) -> Vec<KeyPair> {
    (0..count)
        .map(|_| checked_keypair_with_algorithm(Algorithm::BlsNormal))
        .collect()
}

fn bls_topology(count: usize) -> (Vec<KeyPair>, Topology) {
    let keypairs = bls_keypairs(count);
    let topology = test_topology_with_keys(keypairs.iter());
    (keypairs, topology)
}

fn checked_da_ack_signature(byte: u8) -> Signature {
    Signature::try_from_bytes(&[byte; 64])
        .expect("checked core block DA acknowledgement signature fixture")
}

fn test_da_commitment_record(
    lane_id: LaneId,
    epoch: u64,
    sequence: u64,
    tags: [u8; 5],
) -> DaCommitmentRecord {
    let [blob, manifest, proof, ticket, acknowledgement] = tags;
    DaCommitmentRecord::new(
        lane_id,
        epoch,
        sequence,
        BlobDigest::new([blob; 32]),
        ManifestDigest::new([manifest; 32]),
        DaProofScheme::MerkleSha256,
        Hash::prehashed([proof; 32]),
        None,
        RetentionClass::default(),
        StorageTicketId::new([ticket; 32]),
        checked_da_ack_signature(acknowledgement),
    )
}

fn signed_da_commitment_test_block(
    state: &State,
    leader: &KeyPair,
    time_source: &TimeSource,
    bundle: DaCommitmentBundle,
) -> SignedBlock {
    let builder = BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_da_commitments(Some(bundle));
    with_current_state_da_sidecars(builder, state)
        .sign(leader.private_key())
        .unpack(|_| {})
        .into()
}

fn signed_da_pin_intent_test_block(
    state: &State,
    leader: &KeyPair,
    time_source: &TimeSource,
    bundle: DaPinIntentBundle,
) -> SignedBlock {
    BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_da_pin_intents(Some(bundle))
        .sign(leader.private_key())
        .unpack(|_| {})
        .into()
}

fn raw_block_with_da_sidecars(
    da_commitments: Option<DaCommitmentBundle>,
    da_pin_intents: Option<DaPinIntentBundle>,
) -> SignedBlock {
    let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let policies = iroha_data_model::da::commitment::DaProofPolicyBundle::new(Vec::new());
    let mut header = BlockHeader::new(nonzero!(2_u64), None, None, None, 1, 0);
    header.set_da_proof_policies_hash(Some(HashOf::new(&policies)));
    let signature = BlockSignature::new(
        0,
        checked_block_signature(signer.private_key(), header.hash()),
    );
    let mut block = SignedBlock::presigned_with_payload(
        signature,
        BlockPayload {
            header,
            transactions: Vec::new(),
            external_entrypoints: Vec::new(),
            execution_context: None,
            da_commitments: None,
            da_proof_policies: Some(policies),
            da_pin_intents: None,
            previous_roster_evidence: None,
            npos_consensus_effects: None,
        },
    );
    block.replace_da_sidecars_for_testing(da_commitments, da_pin_intents);
    block
}

#[test]
fn da_sidecar_validation_rejects_noncanonical_empty_bundles() {
    let commitments = raw_block_with_da_sidecars(Some(DaCommitmentBundle::default()), None);
    assert_eq!(
        ValidBlock::validate_da_sidecar_hashes(&commitments),
        Err(BlockValidationError::NonCanonicalEmptyDaCommitmentBundle)
    );

    let pin_intents = raw_block_with_da_sidecars(None, Some(DaPinIntentBundle::default()));
    assert_eq!(
        ValidBlock::validate_da_sidecar_hashes(&pin_intents),
        Err(BlockValidationError::NonCanonicalEmptyDaPinIntentBundle)
    );
}

fn settlement_merge_reference_fixture() -> CertifiedMergeLedgerReference {
    let validator_set = Vec::<PeerId>::new();
    CertifiedMergeLedgerReference {
        version: 1,
        entry_hash: HashOf::from_untyped_unchecked(Hash::new(b"block-settlement-sidecar")),
        encoded_len: 1,
        epoch_id: 1,
        execution_batch_hash: None,
        entrypoint_count: None,
        entrypoint_merkle_root: None,
        result_merkle_root: None,
        base_state_height: None,
        base_state_hash: None,
        merge_qc: MergeQuorumCertificate {
            view: 0,
            epoch_id: 1,
            carrier_height: 1,
            carrier_parent_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"block-settlement-parent",
            )),
            chain_id_digest: Hash::new(b"block-settlement-chain"),
            validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
            validator_set_hash: HashOf::new(&validator_set),
            validator_set,
            signers_bitmap: Vec::new(),
            signer_proofs: Vec::new(),
            aggregate_signature: Vec::new(),
            message_digest: Hash::new(b"block-settlement-qc"),
        },
    }
}

#[test]
fn merge_reference_admission_rejects_partial_and_accepts_full_execution_projection() {
    let settlement = settlement_merge_reference_fixture();
    ValidBlock::validate_merge_reference_execution_projection(&settlement)
        .expect("settlement-only reference is admissible at the projection boundary");

    let mut partial = settlement.clone();
    partial.entrypoint_count = Some(1);

    let mut full = settlement;
    full.execution_batch_hash = Some(Hash::new(b"execution-batch"));
    full.entrypoint_count = Some(1);
    full.entrypoint_merkle_root = Some(HashOf::from_untyped_unchecked(Hash::new(
        b"execution-entrypoints",
    )));
    full.result_merkle_root = Some(HashOf::from_untyped_unchecked(Hash::new(
        b"execution-results",
    )));
    full.base_state_height = Some(0);
    full.base_state_hash = Some(HashOf::from_untyped_unchecked(Hash::new(b"execution-base")));

    assert!(matches!(
        ValidBlock::validate_merge_reference_execution_projection(&partial),
        Err(BlockValidationError::ExecutionContextInvalid(reason))
            if reason == "certified merge reference has a partial execution-batch binding"
    ));
    ValidBlock::validate_merge_reference_execution_projection(&full)
        .expect("complete execution projection is admissible");

    for invalid_count in [0, MAX_MERGE_EXECUTION_ENTRYPOINTS as u64 + 1] {
        let mut invalid = full.clone();
        invalid.entrypoint_count = Some(invalid_count);
        assert!(matches!(
            ValidBlock::validate_merge_reference_execution_projection(&invalid),
            Err(BlockValidationError::ExecutionContextInvalid(reason))
                if reason.contains("entrypoint count")
        ));
    }
}

fn weighted_merge_reference_fixture(
    signers: &[dm_consensus_v2::ValidatorIndex],
) -> (
    State,
    SignedBlock,
    BlockExecutionContextBundle,
    ConsensusValidationProfile,
) {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(World::new(), Arc::clone(&kura), query);
    state.nexus.write().enabled = true;
    let chain_id = state.chain_id.clone();
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let parent_hash = HashOf::from_untyped_unchecked(Hash::new(b"weighted-merge-parent"));
    let block = SignedBlock::from(ValidBlock::new_dummy_and_modify_header(
        leader.private_key(),
        |header| {
            header.set_prev_block_hash(Some(parent_hash));
        },
    ));

    let mut validators = bls_keypairs(4)
        .into_iter()
        .map(|key| PeerId::new(key.public_key().clone()))
        .collect::<Vec<_>>();
    validators.sort();
    let roster = validators
        .iter()
        .cloned()
        .zip([34_u64, 33, 32, 1])
        .map(|(validator, power)| dm_consensus_v2::ValidatorPower { validator, power })
        .collect::<Vec<_>>();
    let height_context = dm_consensus_v2::HeightContext {
        chain_id: chain_id.clone(),
        protocol_version: dm_consensus_v2::PROTOCOL_VERSION,
        height: block.header().height().get(),
        epoch: 7,
        epoch_end_height: u64::MAX,
        next_epoch_snapshot: None,
        mode: dm_consensus_v2::ConsensusMode::Npos,
        parent_commit_qc: None,
        snapshot_bootstrap: Some(dm_consensus_v2::SnapshotBootstrapAnchor {
            snapshot_height: 1,
            snapshot_block_hash: parent_hash,
            snapshot_block_creation_time_ms: 1,
            snapshot_state_hash: Hash::new(b"weighted-merge-snapshot-state"),
        }),
        quorum: dm_consensus_v2::DualQuorum::from_roster(&roster)
            .expect("weighted fixture has a canonical dual quorum"),
        roster,
        nexus_amx_context_hash: Hash::new(b"weighted-merge-nexus-context"),
        execution_policy_hash: Hash::new(b"test execution policy"),
        da_layout: dm_consensus_v2::DataAvailabilityLayout {
            encoding: dm_consensus_v2::PayloadEncoding::Plain,
            chunk_size_bytes: 1_024,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 4_096,
            max_chunk_count: 4,
        },
        leader_seed: [0x42; 32],
    };
    height_context
        .validate()
        .expect("weighted fixture height context is valid");

    let mut signers_bitmap = vec![0_u8; validators.len().div_ceil(8)];
    for signer in signers {
        signers_bitmap[usize::try_from(*signer).expect("fixture signer fits usize") / 8] |=
            1_u8 << (*signer % 8);
    }
    let signer_proofs = signers
        .iter()
        .copied()
        .map(|signer| iroha_data_model::merge::MergeSignerProof {
            signer,
            proof_of_possession: vec![0xA5; 96],
        })
        .collect();
    let validator_set_hash = HashOf::new(&validators);
    let reference = CertifiedMergeLedgerReference {
        version: 1,
        entry_hash: HashOf::from_untyped_unchecked(Hash::new(b"weighted-merge-sidecar")),
        encoded_len: 1,
        // Merge-ledger epochs are independently contiguous and do not
        // reuse the validator-election epoch from the height context.
        epoch_id: 1,
        execution_batch_hash: None,
        entrypoint_count: None,
        entrypoint_merkle_root: None,
        result_merkle_root: None,
        base_state_height: None,
        base_state_hash: None,
        merge_qc: MergeQuorumCertificate {
            view: block.header().view_change_index(),
            epoch_id: 1,
            carrier_height: block.header().height().get(),
            carrier_parent_hash: parent_hash,
            chain_id_digest: crate::merge::merge_chain_id_digest(&chain_id),
            validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
            validator_set_hash,
            validator_set: validators,
            signers_bitmap,
            signer_proofs,
            aggregate_signature: vec![0x5A; 96],
            message_digest: Hash::new(b"weighted-merge-qc"),
        },
    };
    let profile = ConsensusValidationProfile::SumeragiV2 {
        block_cadence: Duration::from_millis(1),
        context: SumeragiV2ValidationContext::from_height_context(&height_context),
    };
    (
        state,
        block,
        BlockExecutionContextBundle::new(Vec::new()).with_merge_entry(reference),
        profile,
    )
}

#[test]
fn merge_reference_rejects_count_quorum_without_weighted_quorum() {
    let (state, block, bundle, profile) = weighted_merge_reference_fixture(&[1, 2, 3]);
    let view = state.query_view();
    let error = ValidBlock::validate_execution_context_merge_reference(
        &block,
        &state.chain_id,
        &view,
        &bundle,
        &profile,
    )
    .expect_err("three low-power signers hold only 66/100 voting power");

    assert!(matches!(
        error,
        BlockValidationError::ExecutionContextInvalid(reason)
            if reason.contains("dual quorum")
                && reason.contains("insufficient signed voting power")
    ));
}

#[test]
fn merge_reference_accepts_distinct_merge_epoch_with_weighted_quorum() {
    let (state, block, bundle, profile) = weighted_merge_reference_fixture(&[0, 1, 3]);
    let view = state.query_view();
    ValidBlock::validate_execution_context_merge_reference(
        &block,
        &state.chain_id,
        &view,
        &bundle,
        &profile,
    )
    .expect(
        "an independently contiguous merge epoch with three signers holding 68/100 \
                 voting power satisfies both strict quorums",
    );
}

struct AutonomousAnchorFixture {
    state: State,
    topology: Topology,
    block: SignedBlock,
    bundle: BlockExecutionContextBundle,
    profile: ConsensusValidationProfile,
    entrypoint: TransactionEntrypoint,
}

fn autonomous_anchor_fixture(
    lane_incarnation_override: Option<Hash>,
    lane_block_view: u64,
) -> AutonomousAnchorFixture {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let (validator_keys, topology) = bls_topology(2);
    let mut world = World::new();
    for (index, key) in validator_keys.iter().enumerate() {
        insert_consensus_key(
            &mut world,
            &format!("autonomous-anchor-validator-{index}"),
            key,
            0,
            None,
            ConsensusKeyStatus::Active,
        );
    }
    let state = State::new_for_testing(world, Arc::clone(&kura), query);
    let leader = &validator_keys[0];
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);
    let (_, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let proposal_height = 2;
    let epoch = 4;
    let context_id = dm_consensus_v2::HeightContextId(HashOf::from_untyped_unchecked(Hash::new(
        b"block-autonomous-anchor-context",
    )));
    let profile = ConsensusValidationProfile::SumeragiV2 {
        block_cadence: Duration::from_millis(1),
        context: SumeragiV2ValidationContext {
            context_id,
            height: proposal_height,
            epoch,
            consensus_mode: dm_consensus_v2::ConsensusMode::Permissioned,
            view_zero_leader: 0,
            snapshot_bootstrap: None,
            authenticated_height_context: None,
        },
    };
    let context_mode_tag = format!(
        "{}::height-context:{}::epoch:{epoch}",
        dm_consensus_v2::PERMISSIONED_TAG,
        hex::encode(context_id.0.as_ref()),
    );
    let lane_id = LaneId::SINGLE;
    let dataspace_id = DataSpaceId::UNIVERSAL;
    let lane_incarnation = lane_incarnation_override.unwrap_or_else(|| {
        state
            .lane_incarnation_at_height(lane_id, proposal_height)
            .expect("default lane has an active incarnation")
    });
    let (authority, signer) = gen_account_in("autonomous-anchor-control-only");
    let signed = timed_log_transaction_builder(
        &state.chain_id,
        authority,
        &time_source,
        "autonomous anchor control-only",
    )
    .sign(signer.private_key());
    let entrypoint = TransactionEntrypoint::External(signed);
    let entrypoint_hash = Hash::from(entrypoint.hash());
    let mut validator_set = topology.as_ref().to_vec();
    validator_set.sort();
    let validator_count = u32::try_from(validator_set.len()).expect("validator count fits u32");
    let min_quorum = u32::try_from(network_topology::commit_quorum_from_len(
        validator_set.len(),
    ))
    .expect("quorum fits u32");
    let mut descriptor = dm_consensus::LaneBlockDescriptorV1 {
        lane_id,
        dataspace_id,
        lane_incarnation,
        proposal_height,
        previous_lane_block_height: 0,
        previous_lane_block_descriptor_hash: None,
        lane_block_height: 1,
        lane_block_view,
        subject_hash: Hash::new(b"block-autonomous-anchor-subject"),
        payload_ownership_hash: Hash::new(b"block-autonomous-anchor-ownership"),
        rbc_instance_hash: Hash::new(b"block-autonomous-anchor-rbc"),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: vec![entrypoint_hash],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set: validator_set.clone(),
        validator_count,
        min_quorum,
        qc_mode_tag: LaneRelayEnvelope::lane_qc_mode_tag_for(
            lane_id,
            dataspace_id,
            &context_mode_tag,
        ),
        descriptor_hash: Hash::prehashed([0; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    let producer = crate::lane_consensus::deterministic_lane_author(
        &validator_set,
        proposal.descriptor.lane_block_height,
    )
    .cloned()
    .expect("fixture has a deterministic autonomous producer");
    let producer_key = validator_keys
        .iter()
        .find(|key| key.public_key() == producer.public_key())
        .expect("fixture retains the deterministic autonomous producer key");
    let routing_plan =
        test_queue::RoutingPlan::single(test_queue::RoutingDecision::new(lane_id, dataspace_id));
    let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(entrypoint.clone()));
    let chain_id_hash = Hash::new(state.chain_id.clone().into_inner().as_bytes());
    let (reservation_owner_hash, proposal_identity_hash) =
        crate::sumeragi::lane_planner::autonomous_lane_reservation_identity_hashes_for_proposal(
            chain_id_hash,
            context_id,
            epoch,
            &proposal,
            &producer,
        )
        .expect("derive canonical autonomous reservation identity");
    let reservation = test_queue::LaneQueueReservationKeyV2 {
        version: test_queue::LaneQueueReservationKeyV2::VERSION,
        signed_transaction_hash: accepted.hash(),
        entrypoint_hash: entrypoint.hash(),
        queue_plan_admission_binding_hash: Hash::new(
            b"block-native-amx-queue-plan-admission-binding",
        ),
        routing_plan_digest: routing_plan.digest(),
        coordinator_leg: routing_plan.coordinator_leg(),
        lane_id,
        dataspace_id,
        lane_incarnation,
        proposal_height,
        lane_block_height: 1,
        lane_block_view,
        reservation_owner_hash,
        proposal_identity_hash,
    };
    let payload = crate::lane_consensus::LaneExecutablePayloadV1::new_signed_with_reservations(
        chain_id_hash,
        epoch,
        proposal,
        vec![entrypoint.clone()],
        vec![reservation],
        vec![routing_plan],
        vec![None],
        producer,
        producer_key.private_key(),
    )
    .expect("construct valid autonomous anchor payload");
    let envelope = if lane_block_view == 0 {
        crate::lane_consensus::autonomous_lane_payload_envelope(&payload, chain_id_hash, epoch)
            .expect("encode valid autonomous anchor envelope")
    } else {
        let descriptor = &payload.origin_proposal.descriptor;
        AutonomousLanePayloadEnvelopeV1 {
            version: AUTONOMOUS_LANE_PAYLOAD_ENVELOPE_VERSION_V1,
            chain_id_hash,
            epoch,
            lane_id: descriptor.lane_id,
            dataspace_id: descriptor.dataspace_id,
            lane_incarnation: descriptor.lane_incarnation,
            proposal_height: descriptor.proposal_height,
            lane_block_height: descriptor.lane_block_height,
            lane_block_view: descriptor.lane_block_view,
            proposal_hash: payload.origin_proposal.proposal_hash,
            descriptor_hash: descriptor.descriptor_hash,
            payload_hash: payload.payload_hash,
            producer: payload.producer.clone(),
            canonical_payload: norito::to_bytes(&payload)
                .expect("encode negative non-origin-view payload"),
        }
    };
    let bundle =
        BlockExecutionContextBundle::new(Vec::new()).with_autonomous_lane_payloads(vec![envelope]);
    let block: SignedBlock = BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(bundle.clone()))
        .sign(leader.private_key())
        .unpack(|_| {})
        .into();
    AutonomousAnchorFixture {
        state,
        topology,
        block,
        bundle,
        profile,
        entrypoint,
    }
}

fn validate_autonomous_anchor_fixture(
    fixture: &AutonomousAnchorFixture,
    block: &SignedBlock,
    bundle: &BlockExecutionContextBundle,
) -> Result<(), BlockValidationError> {
    let view = fixture.state.query_view();
    ValidBlock::validate_execution_context_autonomous_lane_payloads(
        block,
        &fixture.topology,
        &fixture.state.chain_id,
        &view,
        bundle,
        fixture.profile.clone(),
    )
}

#[test]
fn autonomous_anchor_admission_accepts_exact_control_only_payload() {
    let fixture = autonomous_anchor_fixture(None, 0);
    let view = fixture.state.query_view();
    ValidBlock::validate_execution_context_with_state(
        &fixture.block,
        &fixture.topology,
        &fixture.state.chain_id,
        &view,
        fixture.profile.clone(),
    )
    .expect("exact control-only autonomous anchor must validate");
}

#[test]
fn autonomous_anchor_admission_uses_lane_slot_author_not_global_leader() {
    let fixture = autonomous_anchor_fixture(None, 0);
    let ConsensusValidationProfile::SumeragiV2 {
        block_cadence,
        mut context,
    } = fixture.profile.clone()
    else {
        panic!("autonomous anchor fixture uses a v2 validation profile");
    };
    let payload = crate::lane_consensus::decode_autonomous_lane_payload_envelope(
        &fixture.bundle.autonomous_lane_payloads[0],
        Hash::new(fixture.state.chain_id.clone().into_inner().as_bytes()),
        context.epoch,
    )
    .expect("fixture autonomous payload decodes");
    let global_leader_index = fixture
        .topology
        .as_ref()
        .iter()
        .position(|peer| peer != &payload.producer)
        .expect("two-validator fixture has a global leader distinct from lane author");
    context.view_zero_leader =
        u32::try_from(global_leader_index).expect("fixture global leader index fits u32");
    let profile = ConsensusValidationProfile::SumeragiV2 {
        block_cadence,
        context,
    };
    assert_ne!(
        fixture.topology.as_ref().get(global_leader_index),
        Some(&payload.producer),
        "the regression requires a global leader distinct from the lane-slot author",
    );

    let view = fixture.state.query_view();
    ValidBlock::validate_execution_context_autonomous_lane_payloads(
        &fixture.block,
        &fixture.topology,
        &fixture.state.chain_id,
        &view,
        &fixture.bundle,
        profile,
    )
    .expect("autonomous payload authority must follow the lane slot, not global view");
}

#[test]
fn autonomous_anchor_admission_accepts_exact_durable_slot_retry() {
    let fixture = autonomous_anchor_fixture(None, 0);
    let epoch = fixture
        .profile
        .v2_context()
        .expect("fixture v2 context")
        .epoch;
    let chain_id_hash = Hash::new(fixture.state.chain_id.clone().into_inner().as_bytes());
    let payload = crate::lane_consensus::decode_autonomous_lane_payload_envelope(
        &fixture.bundle.autonomous_lane_payloads[0],
        chain_id_hash,
        epoch,
    )
    .expect("fixture autonomous payload decodes");
    fixture
        .state
        .kura()
        .persist_lane_executable_payload(&payload, chain_id_hash, epoch)
        .expect("persist exact autonomous slot before retry");

    validate_autonomous_anchor_fixture(&fixture, &fixture.block, &fixture.bundle)
        .expect("an exact retry of the durable autonomous slot must remain admissible");
}

#[test]
fn autonomous_anchor_replay_requires_authenticated_v2_finality() {
    let fixture = autonomous_anchor_fixture(None, 0);
    let view = fixture.state.query_view();
    let error = ValidBlock::validate_execution_context_autonomous_lane_payloads(
        &fixture.block,
        &fixture.topology,
        &fixture.state.chain_id,
        &view,
        &fixture.bundle,
        ConsensusValidationProfile::Replay,
    )
    .expect_err("replay must not infer an autonomous anchor context from mutable state");
    assert!(matches!(
        error,
        BlockValidationError::ExecutionContextInvalid(message)
            if message.contains("authenticate v2 finality")
                || message.contains("authenticated v2 finality")
    ));
}

#[test]
fn autonomous_anchor_predecessor_accepts_exact_hash_only_snapshot_artifact() {
    let (state, kura, topology, time_source, leader) = lane_payload_context_fixture();
    let predecessor = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "autonomous-anchor-snapshot-predecessor",
        1,
        None,
    );
    let predecessor_descriptor_hash = predecessor
        .execution_context()
        .and_then(|bundle| bundle.lane_payload_ownerships.first())
        .and_then(|ownership| ownership.lane_block_descriptor_hash)
        .expect("snapshot predecessor descriptor hash");
    let committed = ValidBlock::new_unverified_for_tests(predecessor.clone())
        .commit_unchecked()
        .unpack(|_| {});
    {
        let mut state_block = state.block(committed.as_ref().header());
        let _ = state_block.apply_without_execution(&committed, topology.as_ref().to_vec());
        state_block
            .commit()
            .expect("commit snapshot predecessor state");
    }
    kura.store_block(Arc::new(predecessor))
        .expect("store snapshot predecessor block");
    let successor = signed_lane_payload_context_block(
        &state,
        &topology,
        &leader,
        &time_source,
        "autonomous-anchor-snapshot-successor",
        2,
        Some(predecessor_descriptor_hash),
    );
    kura.force_hash_only_block_for_testing(nonzero!(2_usize))
        .expect("evict snapshot predecessor body");
    let successor_ownership = successor
        .execution_context()
        .and_then(|bundle| bundle.lane_payload_ownerships.first())
        .expect("snapshot successor ownership");
    let successor_proposal = native_amx_coordinator_proposal_from_ownership(successor_ownership)
        .expect("snapshot successor proposal reconstructs");
    let view = state.query_view();
    assert!(
        ValidBlock::autonomous_lane_predecessor_is_current_or_snapshot_anchored(
            &view,
            &successor_proposal,
        ),
        "the exact canonical hash-only predecessor must remain admissible"
    );
}

#[test]
fn autonomous_anchor_admission_rejects_legacy_unknown_tampered_and_duplicate_envelopes() {
    for version in [0, AUTONOMOUS_LANE_PAYLOAD_ENVELOPE_VERSION_V1 + 1] {
        let fixture = autonomous_anchor_fixture(None, 0);
        let mut bundle = fixture.bundle.clone();
        bundle.autonomous_lane_payloads[0].version = version;
        let error = validate_autonomous_anchor_fixture(&fixture, &fixture.block, &bundle)
            .expect_err("unsupported envelope version must fail closed");
        assert!(is_execution_context_invalid(
            &error,
            &["unsupported autonomous lane artifact version"],
        ));
    }

    let fixture = autonomous_anchor_fixture(None, 0);
    let mut tampered = fixture.bundle.clone();
    tampered.autonomous_lane_payloads[0].payload_hash =
        Hash::new(b"tampered autonomous payload identity");
    let error = validate_autonomous_anchor_fixture(&fixture, &fixture.block, &tampered)
        .expect_err("tampered envelope identity must fail closed");
    assert!(is_execution_context_invalid(
        &error,
        &["envelope identity mismatch"],
    ));

    let mut duplicated = fixture.bundle.clone();
    duplicated
        .autonomous_lane_payloads
        .push(duplicated.autonomous_lane_payloads[0].clone());
    let error = validate_autonomous_anchor_fixture(&fixture, &fixture.block, &duplicated)
        .expect_err("duplicate autonomous anchor must fail closed");
    assert!(is_execution_context_invalid(&error, &["strict canonical"],));
}

#[test]
fn autonomous_anchor_admission_rejects_oversized_and_stale_artifacts() {
    let fixture = autonomous_anchor_fixture(None, 0);
    let mut oversized = fixture.bundle.clone();
    oversized.autonomous_lane_payloads[0].canonical_payload =
        vec![0; iroha_data_model::merge::MAX_MERGE_EXECUTION_AUTONOMOUS_SOURCE_BYTES + 1];
    let error = validate_autonomous_anchor_fixture(&fixture, &fixture.block, &oversized)
        .expect_err("oversized autonomous payload must fail closed");
    assert!(is_execution_context_invalid(
        &error,
        &["envelope byte limit exceeded"],
    ));

    let stale = autonomous_anchor_fixture(Some(Hash::new(b"retired lane incarnation")), 0);
    let error = validate_autonomous_anchor_fixture(&stale, &stale.block, &stale.bundle)
        .expect_err("stale lane incarnation must fail closed");
    assert!(is_execution_context_invalid(
        &error,
        &["active proposal-height lane incarnation"],
    ));

    let non_origin_view = autonomous_anchor_fixture(None, 1);
    let error = validate_autonomous_anchor_fixture(
        &non_origin_view,
        &non_origin_view.block,
        &non_origin_view.bundle,
    )
    .expect_err("non-zero origin lane view must fail closed");
    assert!(is_execution_context_invalid(
        &error,
        &["global anchor hint is invalid"],
    ));
}

#[test]
fn autonomous_anchor_admission_enforces_count_aggregate_and_control_only_bounds() {
    let fixture = autonomous_anchor_fixture(None, 0);
    let envelope = fixture.bundle.autonomous_lane_payloads[0].clone();
    let too_many = vec![envelope.clone(); MAX_MERGE_EXECUTION_ENTRYPOINTS + 1];
    let error = ValidBlock::validate_autonomous_lane_payload_envelope_budget(&too_many)
        .expect_err("envelope count beyond the hard bound must fail closed");
    assert!(is_execution_context_invalid(&error, &["envelope count"]));

    let mut aggregate_member = envelope;
    aggregate_member.canonical_payload =
        vec![0; iroha_data_model::merge::MAX_MERGE_EXECUTION_AUTONOMOUS_SOURCE_BYTES];
    let aggregate_oversized = vec![aggregate_member; 4];
    let error = ValidBlock::validate_autonomous_lane_payload_envelope_budget(&aggregate_oversized)
        .expect_err("aggregate autonomous envelope bytes must be bounded");
    assert!(is_execution_context_invalid(
        &error,
        &["aggregate byte limit"],
    ));

    let mut carrier = fixture.block.clone();
    carrier.set_external_entrypoints(vec![fixture.entrypoint.clone()]);
    let error = validate_autonomous_anchor_fixture(&fixture, &carrier, &fixture.bundle)
        .expect_err("carrier execution must not repeat an autonomous entrypoint");
    assert!(is_execution_context_invalid(
        &error,
        &["anchors must be control-only"],
    ));
}

#[test]
fn autonomous_anchor_budget_is_ambient_layout_invariant() {
    let fixture = autonomous_anchor_fixture(None, 0);
    let mut exact_limit = fixture.bundle.autonomous_lane_payloads[0].clone();
    exact_limit
        .canonical_payload
        .resize(MAX_MERGE_EXECUTION_BATCH_BYTES, 0);
    let initial_len = norito::encode_canonical(&exact_limit)
        .expect("encode exact-limit autonomous envelope")
        .len();
    let envelope_overhead = initial_len
        .checked_sub(exact_limit.canonical_payload.len())
        .expect("framed envelope contains its canonical payload");
    exact_limit.canonical_payload.resize(
        MAX_MERGE_EXECUTION_BATCH_BYTES
            .checked_sub(envelope_overhead)
            .expect("autonomous envelope overhead fits the aggregate budget"),
        0,
    );
    assert_eq!(
        norito::encode_canonical(&exact_limit)
            .expect("re-encode exact-limit autonomous envelope")
            .len(),
        MAX_MERGE_EXECUTION_BATCH_BYTES
    );

    let baseline = ValidBlock::validate_autonomous_lane_payload_envelope_budget(
        core::slice::from_ref(&exact_limit),
    );
    assert_eq!(baseline, Ok(()));
    let alternate = {
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        ValidBlock::validate_autonomous_lane_payload_envelope_budget(core::slice::from_ref(
            &exact_limit,
        ))
    };
    assert_eq!(
        alternate, baseline,
        "block admission must account exact canonical envelope bytes"
    );
}

fn state_confidential_features_at_height(
    state: &State,
    height: u64,
) -> Option<ConfidentialFeatureDigest> {
    let view = state.query_view();
    let digest =
        compute_confidential_feature_digest(view.world(), view.zk(), view.sccp_registry(), height);
    (!digest.is_empty()).then_some(digest)
}

fn with_current_state_da_sidecars(
    builder: BlockBuilder<Chained>,
    state: &State,
) -> BlockBuilder<Chained> {
    let height = builder.0.header.height().get();
    let nexus = state.nexus_snapshot();
    let proof_policies = crate::da::active_proof_policy_bundle_at_height(&nexus, height);
    builder
        .with_da_proof_policies(Some(proof_policies))
        .with_confidential_features(state_confidential_features_at_height(state, height))
}

fn with_current_state_confidential_features(
    mut block: SignedBlock,
    state: &State,
    signers: &[(u64, &PrivateKey)],
) -> SignedBlock {
    let mut header = block.header();
    header.set_confidential_features(state_confidential_features_at_height(
        state,
        header.height().get(),
    ));
    block.replace_header_for_testing(header);
    let block_hash = block.hash();
    let signatures = signers
        .iter()
        .map(|(index, private_key)| {
            BlockSignature::new(*index, checked_block_signature(private_key, block_hash))
        })
        .collect();
    block
        .replace_signatures(signatures)
        .expect("replace signatures after refreshing confidential test sidecar");
    block
}

fn install_test_lane_manifests_for_keypairs(state: &State, keypairs: &[KeyPair]) {
    let validators = keypairs
        .iter()
        .map(|keypair| AccountId::new(keypair.public_key().clone()))
        .collect::<Vec<_>>();
    let validator_bindings = validators
        .iter()
        .map(
            |validator| crate::governance::manifest::ManifestValidatorBinding {
                validator: validator.clone(),
                peer_id: PeerId::from(
                    validator
                        .try_signatory()
                        .expect("manifest test validators must be single-signatory")
                        .clone(),
                ),
                torii_url: None,
            },
        )
        .collect::<Vec<_>>();
    let statuses = state
        .nexus_snapshot()
        .lane_catalog
        .lanes()
        .iter()
        .map(|lane| {
            let status = crate::governance::manifest::LaneManifestStatus {
                lane: lane.id,
                alias: lane.alias.clone(),
                dataspace: lane.dataspace_id,
                visibility: lane.visibility,
                storage: lane.storage,
                governance: Some("test-governance".to_owned()),
                manifest_path: Some(PathBuf::from("/tmp/block-test-lane-manifest.json")),
                governance_rules: Some(crate::governance::manifest::GovernanceRules {
                    validators: validators.clone(),
                    validator_bindings: validator_bindings.clone(),
                    ..crate::governance::manifest::GovernanceRules::default()
                }),
                privacy_commitments: Vec::new(),
            };
            (lane.id, status)
        })
        .collect();
    state.install_lane_manifests(&Arc::new(
        crate::governance::manifest::LaneManifestRegistry::from_statuses(statuses),
    ));
}

fn static_test_lane_incarnation(
    chain_id: &ChainId,
    catalog: &LaneCatalog,
    lane_id: LaneId,
) -> Hash {
    const DOMAIN: &[u8] = b"iroha:nexus:lane-incarnation:static:v1\0";
    let lane = catalog
        .lanes()
        .iter()
        .find(|lane| lane.id == lane_id)
        .expect("test lane exists in catalog");
    let catalog_hash = dm_nexus::LaneLifecycleParameterV1::catalog_hash(catalog);
    let preimage = (chain_id.clone(), catalog_hash, lane.id, lane.clone()).encode();
    Hash::new_from_chunks(&[DOMAIN, preimage.as_slice()])
}

fn insert_consensus_key(
    world: &mut World,
    name: &str,
    keypair: &KeyPair,
    activation_height: u64,
    expiry_height: Option<u64>,
    status: ConsensusKeyStatus,
) -> ConsensusKeyId {
    let peer_id = PeerId::from(keypair.public_key().clone());
    let mut peers = world.peers.block();
    let _ = peers.get_mut().push(peer_id);
    peers.commit();
    let id = ConsensusKeyId::new(
        ConsensusKeyRole::Validator,
        Ident::from_str(name).expect("consensus key name parses"),
    );
    let pop = match keypair
        .public_key()
        .try_algorithm()
        .expect("fixture public key must be valid")
    {
        Algorithm::BlsNormal => Some(
            iroha_crypto::bls_normal_pop_prove(keypair.private_key())
                .expect("pop for consensus key"),
        ),
        Algorithm::BlsSmall => Some(
            iroha_crypto::bls_small_pop_prove(keypair.private_key())
                .expect("pop for consensus key"),
        ),
        _ => None,
    };
    let record = ConsensusKeyRecord {
        id: id.clone(),
        public_key: keypair.public_key().clone(),
        pop,
        activation_height,
        expiry_height,
        hsm: None,
        replaces: None,
        status,
    };
    world.consensus_keys.insert(id.clone(), record.clone());
    let pk_label = record.public_key.to_string();
    world
        .consensus_keys_by_pk
        .insert(pk_label, vec![id.clone()]);
    id
}

fn insert_active_consensus_keys(world: &mut World, keypairs: &[KeyPair]) {
    for (index, keypair) in keypairs.iter().enumerate() {
        insert_consensus_key(
            world,
            &format!("validator-{index}"),
            keypair,
            0,
            None,
            ConsensusKeyStatus::Active,
        );
    }
}

#[cfg(feature = "bls")]
#[test]
fn bls_normal_public_key_check_uses_checked_algorithm_access() {
    let bls_key = checked_seeded_keypair(b"checked-bls-key", Algorithm::BlsNormal);
    let ed25519_key = checked_seeded_keypair(b"checked-ed25519-key", Algorithm::Ed25519);

    assert!(ValidBlock::is_bls_normal_public_key(bls_key.public_key()));
    assert!(!ValidBlock::is_bls_normal_public_key(
        ed25519_key.public_key()
    ));
}

#[derive(Clone, Default)]
struct CountingSoracloudRuntime {
    ordered_mailbox_calls: Arc<parking_lot::Mutex<Vec<Hash>>>,
    state_mutations: Vec<SoracloudDeterministicStateMutation>,
}

impl CountingSoracloudRuntime {
    fn ordered_mailbox_call_count(&self) -> usize {
        self.ordered_mailbox_calls.lock().len()
    }

    fn with_state_mutations(state_mutations: Vec<SoracloudDeterministicStateMutation>) -> Self {
        Self {
            ordered_mailbox_calls: Arc::default(),
            state_mutations,
        }
    }
}

impl SoracloudRuntimeReadHandle for CountingSoracloudRuntime {
    fn snapshot(&self) -> SoracloudRuntimeSnapshot {
        SoracloudRuntimeSnapshot::default()
    }

    fn state_dir(&self) -> PathBuf {
        PathBuf::from("/tmp/iroha-soracloud-runtime-test")
    }
}

impl SoracloudRuntime for CountingSoracloudRuntime {
    fn execute_local_read(
        &self,
        _request: SoracloudLocalReadRequest,
    ) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
        Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            "local reads are not used in this test runtime",
        ))
    }

    fn execute_ordered_mailbox(
        &self,
        request: SoracloudOrderedMailboxExecutionRequest,
    ) -> Result<SoracloudOrderedMailboxExecutionResult, SoracloudRuntimeExecutionError> {
        self.ordered_mailbox_calls
            .lock()
            .push(request.mailbox_message.message_id);

        Ok(SoracloudOrderedMailboxExecutionResult {
            state_mutations: self.state_mutations.clone(),
            outbound_mailbox_messages: Vec::new(),
            response_bytes: Vec::new(),
            content_type: None,
            runtime_state: Some(SoraServiceRuntimeStateV1 {
                schema_version: iroha_data_model::soracloud::SORA_SERVICE_RUNTIME_STATE_VERSION_V1,
                service_name: request.deployment.service_name.clone(),
                active_service_version: request.deployment.current_service_version.clone(),
                health_status: SoraServiceHealthStatusV1::Healthy,
                load_factor_bps: 111,
                materialized_bundle_hash: request.bundle.container.bundle_hash,
                rollout_handle: request
                    .deployment
                    .active_rollout
                    .as_ref()
                    .map(|rollout| rollout.rollout_handle.clone()),
                pending_mailbox_message_count: request
                    .authoritative_pending_mailbox_messages
                    .saturating_sub(1),
                last_receipt_id: None,
            }),
            runtime_receipt: SoraRuntimeReceiptV1 {
                schema_version: iroha_data_model::soracloud::SORA_RUNTIME_RECEIPT_VERSION_V1,
                receipt_id: Hash::new(
                    format!(
                        "test-receipt:{}:{}",
                        request.deployment.service_name, request.mailbox_message.message_id
                    )
                    .as_bytes(),
                ),
                service_name: request.deployment.service_name,
                service_version: request.deployment.current_service_version,
                handler_name: request.mailbox_message.to_handler.clone(),
                handler_class: request
                    .handler
                    .as_ref()
                    .map(|handler| handler.class)
                    .unwrap_or(SoraServiceHandlerClassV1::Update),
                request_commitment: request.mailbox_message.payload_commitment,
                result_commitment: Hash::new(
                    format!("test-result:{}", request.mailbox_message.message_id).as_bytes(),
                ),
                certified_by: SoraCertifiedResponsePolicyV1::None,
                emitted_sequence: request.execution_sequence,
                mailbox_message_id: Some(request.mailbox_message.message_id),
                journal_artifact_hash: None,
                checkpoint_artifact_hash: None,
                placement_id: None,
                selected_validator_account_id: None,
                selected_peer_id: None,
            },
        })
    }

    fn execute_apartment(
        &self,
        _request: SoracloudApartmentExecutionRequest,
    ) -> Result<SoracloudApartmentExecutionResult, SoracloudRuntimeExecutionError> {
        Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            "apartments are not used in this test runtime",
        ))
    }
}

fn seed_soracloud_mailbox_fixture(
    world: &mut World,
    state_bindings: Vec<SoraStateBindingV1>,
) -> (iroha_data_model::name::Name, Hash) {
    let service_name: iroha_data_model::name::Name = "portal".parse().expect("valid service name");
    let service_version = "2026.1".to_string();
    let bundle_hash = Hash::new(b"bundle:portal:2026.1");
    let bundle = SoraDeploymentBundleV1 {
        schema_version: iroha_data_model::soracloud::SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container: SoraContainerManifestV1 {
            schema_version: iroha_data_model::soracloud::SORA_CONTAINER_MANIFEST_VERSION_V1,
            runtime: SoraContainerRuntimeV1::Ivm,
            bundle_hash,
            bundle_path: "/bundles/portal.ivm".to_string(),
            entrypoint: "main".to_string(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            inrou: None,
            required_config_names: Vec::new(),
            required_secret_names: Vec::new(),
            config_exports: Vec::new(),
            capabilities: SoraCapabilityPolicyV1 {
                network: SoraNetworkPolicyV1::Isolated,
                allow_wallet_signing: false,
                allow_state_writes: false,
                allow_model_inference: false,
                allow_model_training: false,
            },
            resources: SoraResourceLimitsV1 {
                cpu_millis: NonZeroU32::new(500).expect("nonzero cpu"),
                memory_bytes: NonZeroU64::new(16 * 1024 * 1024).expect("nonzero memory"),
                ephemeral_storage_bytes: NonZeroU64::new(16 * 1024 * 1024)
                    .expect("nonzero storage"),
                max_open_files: NonZeroU32::new(256).expect("nonzero files"),
                max_tasks: NonZeroU16::new(16).expect("nonzero tasks"),
            },
            lifecycle: SoraLifecycleHooksV1 {
                start_grace_secs: NonZeroU32::new(5).expect("nonzero start grace"),
                stop_grace_secs: NonZeroU32::new(5).expect("nonzero stop grace"),
                healthcheck_path: Some("/health".to_string()),
            },
        },
        service: SoraServiceManifestV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_MANIFEST_VERSION_V1,
            service_name: service_name.clone(),
            service_version: service_version.clone(),
            execution_plane:
                iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::DeterministicService,
            container: SoraContainerManifestRefV1 {
                manifest_hash: Hash::new(b"container-manifest:portal"),
                expected_schema_version:
                    iroha_data_model::soracloud::SORA_CONTAINER_MANIFEST_VERSION_V1,
            },
            replicas: NonZeroU16::new(1).expect("nonzero replicas"),
            route: None,
            rollout: SoraRolloutPolicyV1 {
                canary_percent: 0,
                max_unavailable_replicas: 0,
                health_window_secs: NonZeroU32::new(30).expect("nonzero health window"),
                automatic_rollback_failures: NonZeroU32::new(1).expect("nonzero rollback"),
            },
            economics: iroha_data_model::soracloud::SoraHttpServiceEconomicsV1::default(),
            state_bindings,
            lease_volumes: Vec::new(),
            handlers: vec![SoraServiceHandlerV1 {
                handler_name: "update".parse().expect("valid handler name"),
                class: SoraServiceHandlerClassV1::Update,
                entrypoint: "apply_update".to_string(),
                route_path: Some("/update".to_string()),
                certified_response: SoraCertifiedResponsePolicyV1::None,
                mailbox: Some(SoraMailboxContractV1 {
                    queue_name: "updates".parse().expect("valid queue name"),
                    max_pending_messages: NonZeroU32::new(1_024).expect("nonzero pending limit"),
                    max_message_bytes: NonZeroU64::new(65_536).expect("nonzero message limit"),
                    retention_blocks: NonZeroU32::new(1_440).expect("nonzero retention"),
                }),
            }],
            artifacts: Vec::new(),
        },
    };
    world.soracloud_service_revisions_mut_for_testing().insert(
        (service_name.as_ref().to_owned(), service_version.clone()),
        bundle.clone(),
    );
    world
        .soracloud_service_deployments_mut_for_testing()
        .insert(
            service_name.clone(),
            SoraServiceDeploymentStateV1 {
                schema_version:
                    iroha_data_model::soracloud::SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1,
                service_name: service_name.clone(),
                current_service_version: service_version.clone(),
                current_service_manifest_hash: Hash::new(b"service-manifest:portal"),
                current_container_manifest_hash: Hash::new(b"container-manifest:portal"),
                revision_count: 1,
                process_generation: 1,
                process_started_sequence: 1,
                active_rollout: None,
                last_rollout: None,
                config_generation: 0,
                secret_generation: 0,
                service_configs: BTreeMap::new(),
                service_secrets: BTreeMap::new(),
                service_lease: None,
                lease_volume_states: Vec::new(),
            },
        );
    world.soracloud_service_runtime_mut_for_testing().insert(
        service_name.clone(),
        SoraServiceRuntimeStateV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_RUNTIME_STATE_VERSION_V1,
            service_name: service_name.clone(),
            active_service_version: service_version,
            health_status: SoraServiceHealthStatusV1::Healthy,
            load_factor_bps: 77,
            materialized_bundle_hash: bundle_hash,
            rollout_handle: None,
            pending_mailbox_message_count: 1,
            last_receipt_id: None,
        },
    );
    let message_id = Hash::new(b"portal-mailbox-message");
    world.soracloud_mailbox_messages_mut_for_testing().insert(
        message_id,
        SoraServiceMailboxMessageV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_MAILBOX_MESSAGE_VERSION_V1,
            message_id,
            from_service: service_name.clone(),
            from_handler: "update".parse().expect("valid from handler"),
            to_service: service_name.clone(),
            to_handler: "update".parse().expect("valid to handler"),
            payload_bytes: b"portal-mailbox-payload".to_vec(),
            payload_commitment: Hash::new(b"portal-mailbox-payload"),
            enqueue_sequence: 1,
            available_after_sequence: 1,
            expires_at_sequence: Some(16),
        },
    );
    (service_name, message_id)
}

#[test]
fn try_sign_adds_verifiable_signature_and_clears_verified_flag() {
    let (key_pairs, topology) = bls_topology(2);
    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());

    block.mark_signatures_verified();
    assert!(block.signatures_verified_for_tests());

    block
        .try_sign(&key_pairs[1], &topology)
        .expect("checked valid-block signing succeeds");

    let signature = block
        .as_ref()
        .signatures()
        .find(|signature| signature.index() == 1)
        .expect("signature for requested validator is present");
    signature
        .signature()
        .verify_hash(key_pairs[1].public_key(), block.as_ref().hash())
        .expect("checked valid-block signature verifies");
    assert!(!block.signatures_verified_for_tests());
}

fn sccp_transfer_payload() -> iroha_sccp::SccpPayloadV1 {
    iroha_sccp::SccpPayloadV1::Transfer(iroha_sccp::TransferPayloadV1 {
        version: 1,
        source_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        dest_domain: iroha_sccp::SCCP_DOMAIN_ETH,
        nonce: 1,
        route_revision: 1,
        asset_home_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        asset_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        asset_id: b"xor".to_vec(),
        amount: 10,
        sender_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        sender: b"bridge@sora".to_vec(),
        recipient_codec: iroha_sccp::SCCP_CODEC_EVM_ADDRESS20,
        recipient: vec![0x22; 20],
        route_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        route_id: b"nexus:eth:xor".to_vec(),
    })
}

fn sccp_chain_id() -> ChainId {
    "00000000-0000-0000-0000-000000000000"
        .parse()
        .expect("valid chain id")
}

fn sccp_state_with_account(account_id: &AccountId) -> State {
    let domain_id = DomainId::try_new("sccp", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(account_id);
    let account = Account::new(account_id.clone()).build(account_id);
    let world = World::with([domain], [account], []);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    State::new_with_chain(world, kura, query_handle, sccp_chain_id())
}

fn sccp_accepted_transaction_with_record_count(
    account_id: AccountId,
    keypair: &KeyPair,
    record_count: usize,
) -> AcceptedTransaction<'static> {
    let payload_bytes = iroha_sccp::canonical_sccp_payload_bytes(&sccp_transfer_payload())
        .expect("valid SCCP block fixture payload encodes");
    let overlay = core::iter::repeat_with(|| {
        InstructionBox::from(crate::bridge::test_record_sccp_message(
            payload_bytes.clone(),
        ))
    })
    .take(record_count)
    .collect::<Vec<_>>();
    sccp_accepted_transaction_with_overlay(account_id, keypair, overlay)
}

fn sccp_accepted_transaction_with_overlay(
    account_id: AccountId,
    keypair: &KeyPair,
    overlay: Vec<InstructionBox>,
) -> AcceptedTransaction<'static> {
    let mut bytecode = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: ivm::ivm_mode::ZK,
        vector_length: 0,
        max_cycles: 1,
        abi_version: 1,
    }
    .encode();
    bytecode.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let tx = TransactionBuilder::new(
        sccp_chain_id(),
        account_id,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::IvmProved(IvmProved {
        bytecode: IvmBytecode::from_compiled(bytecode),
        overlay: overlay.into(),
        events_commitment: Hash::new(b"events"),
        gas_policy_commitment: Hash::new(b"gas"),
    }))
    .sign(keypair.private_key());
    AcceptedTransaction::new_unchecked(Cow::Owned(tx))
}

fn sccp_accepted_transaction() -> AcceptedTransaction<'static> {
    let (account_id, keypair) = gen_account_in("sccp");
    sccp_accepted_transaction_with_record_count(account_id, &keypair, 1)
}

fn signed_sccp_block(root: Option<[u8; 32]>) -> SignedBlock {
    let leader = crate::block::checked_keypair();
    BlockBuilder::new(vec![sccp_accepted_transaction()])
        .chain(0, None)
        .with_sccp_commitment_root(root)
        .sign(leader.private_key())
        .unpack(|_| {})
        .into()
}

fn set_single_sccp_transaction_result(
    block: &mut SignedBlock,
    result: dm_transaction::TransactionResultInner,
) {
    let hashes = block
        .external_transactions()
        .map(|transaction| transaction.hash_as_entrypoint())
        .collect::<Vec<_>>();
    block
        .set_transaction_results_with_transcripts(
            Vec::new(),
            &hashes,
            vec![result],
            std::collections::BTreeMap::new(),
            Vec::new(),
            AxtPolicySnapshot::default(),
        )
        .expect("SCCP test block entrypoint hashes should match");
}

#[test]
fn sccp_commitment_root_validation_accepts_matching_root() {
    let mut block = signed_sccp_block(None);
    set_single_sccp_transaction_result(
        &mut block,
        Ok(dm_transaction::DataTriggerSequence::default()),
    );
    let messages = crate::bridge::collect_sccp_messages_from_signed_block(&block);
    let root = crate::bridge::sccp_commitment_root_from_messages(&messages);
    block.set_sccp_commitment_root(root);

    ValidBlock::validate_sccp_commitment_root(&block)
        .expect("matching SCCP commitment root should validate");
}

#[test]
fn sccp_commitment_root_validation_rejects_presence_and_value_mismatches() {
    let mut wrong_root = signed_sccp_block(Some([0xAA; 32]));
    set_single_sccp_transaction_result(
        &mut wrong_root,
        Ok(dm_transaction::DataTriggerSequence::default()),
    );
    let resultless_root = signed_sccp_block(Some([0xAA; 32]));

    let leader = crate::block::checked_keypair();
    let mut root_without_messages: SignedBlock =
        BlockBuilder::new(Vec::<AcceptedTransaction<'static>>::new())
            .chain(0, None)
            .with_sccp_commitment_root(Some([0xBB; 32]))
            .sign(leader.private_key())
            .unpack(|_| {})
            .into();
    root_without_messages
        .set_transaction_results(Vec::new(), &[], Vec::new())
        .expect("empty block result fixture should be valid");

    let mut missing_root = signed_sccp_block(None);
    set_single_sccp_transaction_result(
        &mut missing_root,
        Ok(dm_transaction::DataTriggerSequence::default()),
    );
    let mut root_after_failure = signed_sccp_block(Some([0xAA; 32]));
    set_single_sccp_transaction_result(
        &mut root_after_failure,
        Err(
            dm_transaction::error::TransactionRejectionReason::Validation(
                iroha_data_model::ValidationFail::NotPermitted(
                    "failed SCCP transaction fixture".to_owned(),
                ),
            ),
        ),
    );

    let cases = [
        ("wrong root", wrong_root, (true, true)),
        ("resultless root", resultless_root, (false, true)),
        (
            "root without messages",
            root_without_messages,
            (false, true),
        ),
        ("missing root", missing_root, (true, false)),
        (
            "root after failed result",
            root_after_failure,
            (false, true),
        ),
    ];
    for (label, block, expected_presence) in cases {
        let error = ValidBlock::validate_sccp_commitment_root(&block)
            .expect_err("SCCP commitment mismatch must reject");
        let (expected, actual) = match error {
            BlockValidationError::SccpCommitmentRootMismatch { expected, actual } => {
                (expected, actual)
            }
            other => panic!("unexpected {label} rejection: {other:?}"),
        };
        assert_eq!(
            (expected.is_some(), actual.is_some()),
            expected_presence,
            "unexpected {label} root presence"
        );
    }
}

#[test]
fn sccp_commitment_root_validation_rejects_short_result_vector() {
    let (plain_account, plain_keypair) = gen_account_in("sccp");
    let plain_tx = TransactionBuilder::new(
        sccp_chain_id(),
        plain_account,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .sign(plain_keypair.private_key());
    let plain_hash = plain_tx.hash_as_entrypoint();
    let sccp_entrypoint = sccp_accepted_transaction().entrypoint().clone();
    let accepted_plain = AcceptedTransaction::new_unchecked(Cow::Owned(plain_tx.clone()));
    let leader = crate::block::checked_keypair();
    let mut block: SignedBlock = BlockBuilder::new(vec![accepted_plain])
        .chain(0, None)
        .sign(leader.private_key())
        .unpack(|_| {})
        .into();
    block
        .set_transaction_results(
            Vec::new(),
            &[plain_hash],
            vec![Ok(dm_transaction::DataTriggerSequence::default())],
        )
        .expect("single plain transaction result should attach");
    block.set_external_entrypoints(vec![
        dm_transaction::TransactionEntrypoint::External(plain_tx),
        sccp_entrypoint,
    ]);

    let err = ValidBlock::validate_sccp_commitment_root(&block).expect_err(
        "SCCP validation must reject external SCCP entrypoints without committed results",
    );
    assert!(matches!(
        err,
        BlockValidationError::SccpTransactionResultCountMismatch {
            external_entrypoints: 2,
            results: 1,
        }
    ));
}

#[test]
fn sccp_commitment_root_validation_rejects_invalid_successful_record_payload() {
    let (account_id, keypair) = gen_account_in("sccp");
    let accepted = sccp_accepted_transaction_with_overlay(
        account_id,
        &keypair,
        vec![InstructionBox::from(
            crate::bridge::test_record_sccp_message(b"not a canonical SCCP payload".to_vec()),
        )],
    );
    let leader = crate::block::checked_keypair();
    let mut block: SignedBlock = BlockBuilder::new(vec![accepted])
        .chain(0, None)
        .sign(leader.private_key())
        .unpack(|_| {})
        .into();
    set_single_sccp_transaction_result(
        &mut block,
        Ok(dm_transaction::DataTriggerSequence::default()),
    );

    let err = ValidBlock::validate_sccp_commitment_root(&block)
        .expect_err("successful invalid SCCP record payload must not be hidden by an empty root");
    assert!(matches!(
        err,
        BlockValidationError::SccpInvalidOutboundRecord {
            tx_index: 0,
            instruction_index: 0,
            reason
        } if reason.contains("payload is invalid")
    ));
}

#[test]
fn sccp_commitment_root_change_invalidates_block_signature() {
    let leader = crate::block::checked_keypair();
    let mut block: SignedBlock = BlockBuilder::new(vec![sccp_accepted_transaction()])
        .chain(0, None)
        .sign(leader.private_key())
        .unpack(|_| {})
        .into();
    let signed_hash = block.hash();
    block
        .signatures()
        .next()
        .expect("signed SCCP test block should have a leader signature")
        .signature()
        .verify_hash(leader.public_key(), signed_hash)
        .expect("leader signature should verify before SCCP root change");

    set_single_sccp_transaction_result(
        &mut block,
        Ok(dm_transaction::DataTriggerSequence::default()),
    );
    let messages = crate::bridge::collect_sccp_messages_from_signed_block(&block);
    let root = crate::bridge::sccp_commitment_root_from_messages(&messages)
        .expect("successful SCCP result should have a commitment root");
    block.set_sccp_commitment_root(Some(root));

    assert!(block.header().sccp_commitment_root().is_some());
    assert_ne!(
        signed_hash,
        block.hash(),
        "SCCP root changes must change the signed block hash"
    );
    assert!(
        block
            .signatures()
            .next()
            .expect("signed SCCP test block should retain its leader signature")
            .signature()
            .verify_hash(leader.public_key(), block.hash())
            .is_err(),
        "leader signature must not verify after the SCCP root changes"
    );
}

#[test]
fn sccp_commitment_root_validation_rejects_all_roots_for_successful_duplicates() {
    let (account_id, keypair) = gen_account_in("sccp");
    let accepted = sccp_accepted_transaction_with_record_count(account_id, &keypair, 2);
    let candidate_messages =
        crate::bridge::collect_sccp_messages_from_accepted_transactions(&[accepted.clone()]);
    assert_eq!(
        candidate_messages.len(),
        1,
        "proposal SCCP collection deduplicates outbound replay keys"
    );
    let deduplicated_root = crate::bridge::sccp_commitment_root_from_messages(&candidate_messages)
        .expect("deduplicated candidate root");
    let duplicate_commitment = crate::bridge::test_sccp_hub_commitment(&sccp_transfer_payload());
    let duplicate_inclusive_root =
        iroha_sccp::commitment_merkle_root(&[duplicate_commitment.clone(), duplicate_commitment])
            .expect("duplicate-inclusive candidate root");
    for (label, root) in [
        ("deduplicated", deduplicated_root),
        ("duplicate-inclusive", duplicate_inclusive_root),
    ] {
        let leader = crate::block::checked_keypair();
        let mut block: SignedBlock = BlockBuilder::new(vec![accepted.clone()])
            .chain(0, None)
            .with_sccp_commitment_root(Some(root))
            .sign(leader.private_key())
            .unpack(|_| {})
            .into();
        set_single_sccp_transaction_result(
            &mut block,
            Ok(dm_transaction::DataTriggerSequence::default()),
        );

        let error = ValidBlock::validate_sccp_commitment_root(&block)
            .expect_err("successful duplicate SCCP records must reject every candidate root");
        assert!(
            matches!(
                error,
                BlockValidationError::SccpDuplicateOutboundMessage { .. }
            ),
            "{label} root must not hide duplicate outbound messages"
        );
    }
}

#[test]
fn validate_and_record_transactions_rejects_sccp_roots_after_record_rejection() {
    for record_count in [1, 2] {
        let (account_id, keypair) = gen_account_in("sccp");
        let state = sccp_state_with_account(&account_id);
        let accepted =
            sccp_accepted_transaction_with_record_count(account_id, &keypair, record_count);
        let candidate_messages =
            crate::bridge::collect_sccp_messages_from_accepted_transactions(&[accepted.clone()]);
        assert_eq!(
            candidate_messages.len(),
            1,
            "candidate collection must retain one deduplicated SCCP message"
        );
        let candidate_root = crate::bridge::sccp_commitment_root_from_messages(&candidate_messages)
            .expect("candidate SCCP root");
        let key = crate::bridge::test_sccp_outbound_message_key(&sccp_transfer_payload());
        let leader = crate::block::checked_keypair();
        let new_block = BlockBuilder::new(vec![accepted])
            .chain(0, None)
            .with_sccp_commitment_root(Some(candidate_root))
            .sign(leader.private_key())
            .unpack(|_| {});
        assert_eq!(
            new_block.header().sccp_commitment_root(),
            Some(candidate_root)
        );

        let mut state_block = state.block(new_block.header());
        let mut signed_block: SignedBlock = new_block.into();
        let error = ValidBlock::validate_and_record_transactions(
            &mut signed_block,
            &mut state_block,
            None,
            false,
        )
        .expect_err("rejected SCCP records must reject the signed root");
        assert!(
            signed_block.error(0).is_some(),
            "SCCP record fixture must reject for record count {record_count}"
        );
        assert_eq!(
            signed_block.header().sccp_commitment_root(),
            Some(candidate_root)
        );
        assert!(
            state_block
                .world
                .sccp_outbound_pending_messages
                .get(&key)
                .is_none()
        );
        assert!(matches!(
            error,
            BlockValidationError::SccpCommitmentRootMismatch {
                expected: None,
                actual: Some(_),
            }
        ));
    }
}

#[test]
fn sccp_commitment_root_after_execution_omits_rejected_record_tx() {
    let (account_id, keypair) = gen_account_in("sccp");
    let state = sccp_state_with_account(&account_id);
    let accepted = sccp_accepted_transaction_with_record_count(account_id, &keypair, 1);
    let candidate_messages =
        crate::bridge::collect_sccp_messages_from_accepted_transactions(&[accepted.clone()]);
    assert!(
        crate::bridge::sccp_commitment_root_from_messages(&candidate_messages).is_some(),
        "the pre-execution candidate includes the SCCP record"
    );
    let key = crate::bridge::test_sccp_outbound_message_key(&sccp_transfer_payload());
    let leader = crate::block::checked_keypair();
    let new_block = BlockBuilder::new(vec![accepted])
        .chain(0, None)
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(new_block.header());
    let signed_block: SignedBlock = new_block.into();

    let root = ValidBlock::sccp_commitment_root_after_execution(signed_block, &mut state_block)
        .expect("failed SCCP record should still derive a post-execution root");

    assert_eq!(
        root, None,
        "rejected SCCP records must be omitted from the signed root"
    );
    assert!(
        state_block
            .world
            .sccp_outbound_pending_messages
            .get(&key)
            .is_none(),
        "rejected SCCP records must not persist outbound messages"
    );
}

#[test]
fn validate_and_record_transactions_executes_soracloud_mailbox_runtime_once() {
    let mut world = World::new();
    let (service_name, message_id) = seed_soracloud_mailbox_fixture(&mut world, Vec::new());
    let state = test_state(world);
    let runtime = CountingSoracloudRuntime::default();
    state.set_soracloud_runtime(Some(Arc::new(runtime.clone())));
    let leader = crate::block::checked_keypair();

    let block = BlockBuilder::new(Vec::<AcceptedTransaction<'static>>::new())
        .chain(0, None)
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header);
    let _valid = block.validate_and_record_transactions(&mut state_block);
    state_block.commit().expect("commit first mailbox block");

    {
        let view = state.view();
        let world = view.world();
        let runtime_state = world
            .soracloud_service_runtime()
            .get(&service_name)
            .expect("runtime state after execution");
        let receipt = world
            .soracloud_runtime_receipts()
            .iter()
            .next()
            .map(|(_receipt_id, receipt)| receipt.clone())
            .expect("runtime receipt recorded");

        assert_eq!(runtime.ordered_mailbox_call_count(), 1);
        assert_eq!(runtime_state.pending_mailbox_message_count, 0);
        assert_eq!(runtime_state.last_receipt_id, Some(receipt.receipt_id));
        assert_eq!(receipt.mailbox_message_id, Some(message_id));
    }

    let follow_up_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut follow_up_state_block = state.block(follow_up_header);
    let follow_up_transaction = follow_up_state_block.transaction();
    assert!(
        collect_ready_soracloud_mailbox_messages(&follow_up_transaction).is_empty(),
        "mailbox receipts must suppress re-delivery on later blocks"
    );

    let view = state.view();
    let world = view.world();
    assert_eq!(runtime.ordered_mailbox_call_count(), 1);
    assert_eq!(world.soracloud_runtime_receipts().iter().count(), 1);
}

#[test]
fn validate_and_record_transactions_persists_soracloud_mailbox_state_mutations() {
    let mut world = World::new();
    let binding_name: iroha_data_model::name::Name = "vault".parse().expect("valid binding name");
    let state_key = "/state/private/patient-1".to_string();
    let payload = b"portal-runtime-state-payload".to_vec();
    let payload_commitment = Hash::new(&payload);
    let (service_name, message_id) = seed_soracloud_mailbox_fixture(
        &mut world,
        vec![SoraStateBindingV1 {
            schema_version: SORA_STATE_BINDING_VERSION_V1,
            binding_name: binding_name.clone(),
            scope: iroha_data_model::soracloud::SoraStateScopeV1::ServiceState,
            mutability: SoraStateMutabilityV1::ReadWrite,
            encryption: SoraStateEncryptionV1::Plaintext,
            key_prefix: "/state/private".to_string(),
            max_item_bytes: NonZeroU64::new(512).expect("nonzero item bytes"),
            max_total_bytes: NonZeroU64::new(2_048).expect("nonzero total bytes"),
        }],
    );
    let state = test_state(world);
    let runtime =
        CountingSoracloudRuntime::with_state_mutations(vec![SoracloudDeterministicStateMutation {
            binding_name: binding_name.to_string(),
            state_key: state_key.clone(),
            operation: SoraStateMutationOperationV1::Upsert,
            encryption: SoraStateEncryptionV1::Plaintext,
            payload_bytes: Some(u64::try_from(payload.len()).expect("payload length")),
            payload: Some(payload),
            payload_commitment: Some(payload_commitment),
        }]);
    state.set_soracloud_runtime(Some(Arc::new(runtime.clone())));
    let leader = crate::block::checked_keypair();

    let block = BlockBuilder::new(Vec::<AcceptedTransaction<'static>>::new())
        .chain(0, None)
        .sign(leader.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header);
    let _valid = block.validate_and_record_transactions(&mut state_block);
    state_block.commit().expect("commit mailbox state block");

    let receipt = {
        let view = state.view();
        let world = view.world();
        let runtime_state = world
            .soracloud_service_runtime()
            .get(&service_name)
            .expect("runtime state after state mutation execution");
        let receipt = world
            .soracloud_runtime_receipts()
            .iter()
            .next()
            .map(|(_receipt_id, receipt)| receipt.clone())
            .expect("runtime receipt recorded");
        let entry = world
            .soracloud_service_state_entries()
            .get(&(
                service_name.as_ref().to_owned(),
                binding_name.as_ref().to_owned(),
                state_key.clone(),
            ))
            .expect("mailbox-driven service state entry");

        assert_eq!(runtime.ordered_mailbox_call_count(), 1);
        assert_eq!(runtime_state.pending_mailbox_message_count, 0);
        assert_eq!(runtime_state.last_receipt_id, Some(receipt.receipt_id));
        assert_eq!(receipt.mailbox_message_id, Some(message_id));
        assert_eq!(entry.encryption, SoraStateEncryptionV1::Plaintext);
        assert_eq!(entry.payload_bytes.get(), 28);
        assert_eq!(entry.payload_commitment, payload_commitment);
        assert_eq!(entry.governance_tx_hash, receipt.receipt_id);
        assert_eq!(entry.last_update_sequence, receipt.emitted_sequence);
        assert_eq!(
            entry.source_action,
            SoraServiceLifecycleActionV1::StateMutation
        );
        receipt
    };

    let follow_up_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut follow_up_state_block = state.block(follow_up_header);
    let follow_up_transaction = follow_up_state_block.transaction();
    assert_eq!(
        crate::smartcontracts::isi::soracloud::next_soracloud_audit_sequence(
            &follow_up_transaction
        ),
        receipt.emitted_sequence.saturating_add(1),
        "runtime receipts must advance the shared Soracloud execution sequence"
    );
    assert!(
        collect_ready_soracloud_mailbox_messages(&follow_up_transaction).is_empty(),
        "mailbox receipts must suppress re-delivery after state mutation write-back"
    );
}

fn single_validator_state_fixture(key_name: &str) -> (State, Arc<Kura>, Topology, KeyPair) {
    let kura = Kura::blank_kura_for_testing();
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let topology = Topology::new(vec![PeerId::new(leader.public_key().clone())]);
    let mut world = World::new();
    insert_consensus_key(
        &mut world,
        key_name,
        &leader,
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    let state = State::new_for_testing(world, Arc::clone(&kura), LiveQueryStore::start_test());
    (state, kura, topology, leader)
}

fn keep_voting_single_validator_fixture() -> (State, Topology, KeyPair) {
    let (state, kura, topology, leader) = single_validator_state_fixture("validator");
    commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 0);
    (state, topology, leader)
}

fn committed_blank_state_fixture() -> (State, Topology, PrivateKey, CommittedBlock) {
    let kura = Kura::blank_kura_for_testing();
    let state = State::new(
        World::new(),
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
    );
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (leader_public, leader_private) = leader.into_parts();
    let topology = Topology::new(vec![PeerId::new(leader_public)]);
    let valid = ValidBlock::new_dummy_and_modify_header(&leader_private, |header| {
        header.set_height(nonzero!(1_u64));
        header.creation_time_ms = 0;
    });
    let committed = valid.commit_unchecked().unpack(|_| {});
    {
        let mut state_block = state.block(committed.as_ref().header());
        let _ = state_block.apply_without_execution(&committed, topology.as_ref().to_owned());
        state_block.commit().unwrap();
    }
    kura.store_block(committed.clone())
        .expect("store previous block");
    (state, topology, leader_private, committed)
}

fn stateless_cache_state_fixture() -> (State, Topology, PrivateKey) {
    let kura = Kura::blank_kura_for_testing();
    let mut state = State::new(
        World::new(),
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
    );
    let mut pipeline = state.view().pipeline().clone();
    pipeline.stateless_cache_cap = 64;
    state.set_pipeline(pipeline);
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (leader_public, leader_private) = leader.into_parts();
    let topology = Topology::new(vec![PeerId::new(leader_public)]);
    commit_block_at_height(&state, &kura, &topology, &leader_private, 1, None, 0);
    (state, topology, leader_private)
}

#[allow(clippy::type_complexity)]
fn cacheable_signed_block(
    state: &State,
    leader_private: &PrivateKey,
) -> (
    iroha_primitives::time::MockTimeHandle,
    iroha_primitives::time::MockTimeHandle,
    TimeSource,
    HashOf<SignedTransaction>,
    SignedBlock,
) {
    let (tx_handle, tx_time_source) = TimeSource::new_mock(Duration::from_millis(0));
    let (authority, signer) = gen_account_in("cache-test");
    let transaction =
        timed_log_transaction_builder(&state.chain_id, authority, &tx_time_source, "cacheable")
            .sign(signer.private_key());
    let transaction_hash = transaction.hash();
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction));
    let (block_handle, block_time_source) = TimeSource::new_mock(Duration::from_millis(10));
    let builder = BlockBuilder::new_with_time_source(vec![accepted], block_time_source.clone())
        .chain(0, state.view().latest_block().as_deref());
    let block = with_current_state_da_sidecars(builder, state)
        .sign(leader_private)
        .unpack(|_| {})
        .into();
    (
        tx_handle,
        block_handle,
        block_time_source,
        transaction_hash,
        block,
    )
}

fn sample_genesis_block() -> (ChainId, AccountId, SignedBlock) {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let transaction = TransactionBuilder::new(
        chain_id.clone(),
        genesis_account.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
    let block = SignedBlock::genesis(
        vec![transaction],
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        None,
        None,
    );
    (chain_id, genesis_account, block)
}

fn legacy_static_validation(
    signed: &SignedBlock,
    topology: &Topology,
    state: &State,
    time_source: &TimeSource,
) -> Result<(), BlockValidationError> {
    ValidBlock::validate_static_state_dependent(
        signed,
        topology,
        &state.chain_id,
        &ALICE_ID,
        &state.query_view(),
        false,
        time_source,
        false,
        ConsensusValidationProfile::LegacyLive,
    )
    .map(|_| ())
}

fn validate_static_snapshot(
    signed: &SignedBlock,
    topology: &Topology,
    state: &State,
    time_source: &TimeSource,
) -> Result<(), BlockValidationError> {
    let static_data = ValidBlock::validate_static_state_dependent(
        signed,
        topology,
        &state.chain_id,
        &ALICE_ID,
        &state.query_view(),
        false,
        time_source,
        false,
        ConsensusValidationProfile::LegacyLive,
    )?;
    let prepared_txs = ValidBlock::prepare_external_transactions(signed);
    let committed_heights = ValidBlock::committed_heights_for_prepared_transactions(
        &prepared_txs,
        &state.transactions.view(),
    );
    #[cfg(feature = "telemetry")]
    let metrics = Some(&state.telemetry);
    #[cfg(not(feature = "telemetry"))]
    let metrics = ();
    ValidBlock::validate_static_with_snapshot(
        signed,
        &state.chain_id,
        &ALICE_ID,
        &static_data,
        &committed_heights,
        &prepared_txs,
        metrics,
    )
}

fn keep_voting_rejection(
    signed: SignedBlock,
    topology: &Topology,
    state: &State,
    time_source: &TimeSource,
    context: &str,
) -> Box<BlockValidationError> {
    let mut voting_block = None;
    let result = ValidBlock::validate_keep_voting_block(
        signed,
        topology,
        &state.chain_id,
        &ALICE_ID,
        time_source,
        state,
        &mut voting_block,
        false,
    )
    .unpack(|_| {});
    let Err((_, error)) = result else {
        panic!("{context}");
    };
    error
}

fn timed_log_transaction_builder(
    chain_id: &ChainId,
    authority: AccountId,
    time_source: &TimeSource,
    message: &str,
) -> TransactionBuilder {
    TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        authority,
        time_source,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, message.to_owned())])
}

fn is_execution_context_invalid(error: &BlockValidationError, expected_fragments: &[&str]) -> bool {
    let BlockValidationError::ExecutionContextInvalid(message) = error else {
        return false;
    };
    expected_fragments
        .iter()
        .all(|&fragment| message.contains(fragment))
}

fn reject_at_block_time(
    signed: SignedBlock,
    topology: &Topology,
    state: &State,
    context: &str,
) -> Box<BlockValidationError> {
    let (_handle, time_source) = TimeSource::new_mock(signed.header().creation_time());
    keep_voting_rejection(signed, topology, state, &time_source, context)
}

fn assert_keep_voting_accepts(
    signed: SignedBlock,
    topology: &Topology,
    state: &State,
    time_source: &TimeSource,
    context: &str,
) {
    let mut voting_block = None;
    let result = ValidBlock::validate_keep_voting_block(
        signed,
        topology,
        &state.chain_id,
        &ALICE_ID,
        time_source,
        state,
        &mut voting_block,
        false,
    )
    .unpack(|_| {});
    if let Err((_, error)) = result {
        panic!("{context}: {error:?}");
    }
}

fn commit_block_at_height(
    state: &State,
    kura: &Arc<Kura>,
    topology: &Topology,
    leader_private: &PrivateKey,
    height: u64,
    prev_hash: Option<HashOf<BlockHeader>>,
    creation_time_ms: u64,
) -> HashOf<BlockHeader> {
    let valid = ValidBlock::new_dummy_and_modify_header(leader_private, |header| {
        header.set_height(NonZeroU64::new(height).expect("non-zero height in commit helper"));
        header.set_prev_block_hash(prev_hash);
        header.creation_time_ms = creation_time_ms;
    });
    let committed = valid.commit_unchecked().unpack(|_| {});
    {
        let mut state_block = state.block(committed.as_ref().header());
        let _ = state_block.apply_without_execution(&committed, topology.as_ref().to_owned());
        state_block.commit().unwrap();
    }
    kura.store_block(committed.clone())
        .expect("store committed block");
    committed.as_ref().hash()
}

fn commit_block_with_applied_lane_predecessors(
    state: &State,
    kura: &Arc<Kura>,
    topology: &Topology,
    leader_private: &PrivateKey,
    lanes: &[(LaneId, DataSpaceId)],
) -> HashOf<BlockHeader> {
    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let mut transactions = Vec::with_capacity(lanes.len());
    for index in 0..lanes.len() {
        let (authority, signer) = gen_account_in(&format!("lane-predecessor-{index}"));
        transactions.push(
            TransactionBuilder::new_with_time_source(
                state.chain_id.clone(),
                authority,
                &time_source,
                dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, format!("lane-predecessor-{index}"))])
            .sign(signer.private_key()),
        );
        time_handle.advance(Duration::from_millis(1));
    }
    let accepted = transactions
        .iter()
        .cloned()
        .map(|tx| AcceptedTransaction::new_unchecked(Cow::Owned(tx)))
        .collect::<Vec<_>>();
    transactions.sort_unstable_by_key(SignedTransaction::hash_as_entrypoint);
    let ownerships = lanes
        .iter()
        .zip(&transactions)
        .enumerate()
        .map(|(index, (&(lane_id, dataspace_id), transaction))| {
            sample_lane_payload_ownership_for_context_at_slot(
                1,
                0,
                lane_id,
                dataspace_id,
                state
                    .lane_incarnation_at_height(lane_id, 1)
                    .expect("predecessor lane incarnation at genesis height"),
                1,
                0,
                vec![u64::try_from(index).expect("predecessor index fits u64")],
                vec![Hash::from(transaction.hash_as_entrypoint())],
                topology.as_ref(),
            )
        })
        .collect::<Vec<_>>();
    let proposals = ownerships
        .iter()
        .map(|ownership| {
            native_amx_coordinator_proposal_from_ownership(ownership)
                .expect("applied predecessor proposal reconstructs")
        })
        .collect::<Vec<_>>();
    let external = transactions
        .iter()
        .zip(lanes)
        .map(|(transaction, &(lane_id, dataspace_id))| {
            ExternalExecutionContext::new(transaction.hash_as_entrypoint(), lane_id, dataspace_id)
        })
        .collect();
    let execution_context =
        BlockExecutionContextBundle::new(external).with_lane_payload_ownerships(ownerships);
    let mut signed: SignedBlock = with_current_state_da_sidecars(
        BlockBuilder::new_with_time_source(accepted, time_source)
            .chain(0, None)
            .with_execution_context(Some(execution_context)),
        state,
    )
    .sign(leader_private)
    .unpack(|_| {})
    .into();
    let entrypoint_hashes = signed
        .external_entrypoints_cloned()
        .map(|entrypoint| entrypoint.hash())
        .collect::<Vec<_>>();
    signed
        .set_transaction_results(
            Vec::new(),
            &entrypoint_hashes,
            vec![Ok(DataTriggerSequence::default()); lanes.len()],
        )
        .expect("attach canonical predecessor results");
    let committed = ValidBlock::new_unverified_for_tests(signed.clone())
        .commit_unchecked()
        .unpack(|_| {});
    {
        let mut state_block = state.block(committed.as_ref().header());
        let _ = state_block.apply_without_execution(&committed, topology.as_ref().to_owned());
        state_block.commit().unwrap();
    }
    kura.store_block(Arc::new(signed))
        .expect("store applied lane predecessor block");
    for proposal in proposals {
        kura.persist_lane_block_application_receipt(&proposal)
            .expect("persist applied lane predecessor receipt");
    }
    committed.as_ref().hash()
}

fn bind_applied_lane_predecessor(kura: &Kura, ownership: &mut SumeragiLanePayloadOwnership) {
    let previous_height = ownership
        .lane_block_height
        .checked_sub(1)
        .expect("candidate lane block height is non-zero");
    let receipt = kura
        .read_lane_block_application_receipt(ownership.lane_id, previous_height)
        .expect("applied canonical lane predecessor receipt");
    ownership.previous_lane_block_descriptor_hash =
        Some(receipt.proposal.descriptor.descriptor_hash);
    let replay_hashes = ownership
        .compute_replay_hashes()
        .expect("candidate ownership replay hashes recompute");
    ownership.subject_hash = replay_hashes.subject_hash;
    ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
    ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
    ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);
}

fn sample_lane_payload_ownership_for_context(
    proposal_height: u64,
    proposal_view: u64,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_incarnation: Hash,
    accepted_candidate_indices: Vec<u64>,
    candidate_hashes: Vec<Hash>,
    validator_set: &[PeerId],
) -> SumeragiLanePayloadOwnership {
    sample_lane_payload_ownership_for_context_at_slot(
        proposal_height,
        proposal_view,
        lane_id,
        dataspace_id,
        lane_incarnation,
        proposal_height,
        proposal_view,
        accepted_candidate_indices,
        candidate_hashes,
        validator_set,
    )
}

fn sample_lane_payload_ownership_for_context_at_slot(
    proposal_height: u64,
    proposal_view: u64,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_incarnation: Hash,
    lane_block_height: u64,
    lane_block_view: u64,
    accepted_candidate_indices: Vec<u64>,
    candidate_hashes: Vec<Hash>,
    validator_set: &[PeerId],
) -> SumeragiLanePayloadOwnership {
    let qc_mode_tag = LaneRelayEnvelope::lane_qc_mode_tag_for(lane_id, dataspace_id, "block-test");
    let mut descriptor_validator_set = validator_set.to_vec();
    descriptor_validator_set.sort();
    descriptor_validator_set.dedup();
    let validator_count =
        u32::try_from(descriptor_validator_set.len()).expect("test validator count fits u32");
    let min_quorum = u32::try_from(network_topology::commit_quorum_from_len(
        descriptor_validator_set.len(),
    ))
    .expect("test quorum fits u32");
    let previous_lane_block_height = lane_block_height
        .checked_sub(1)
        .expect("test lane block height is non-zero");
    let mut ownership = SumeragiLanePayloadOwnership {
        proposal_height,
        proposal_view,
        lane_id,
        dataspace_id,
        lane_incarnation,
        lane_block_height,
        lane_block_view,
        subject_hash: Hash::new(b"block-test lane subject placeholder"),
        qc_mode_tag,
        accepted_candidate_indices,
        accepted_transaction_hashes: candidate_hashes,
        previous_lane_block_height,
        previous_lane_block_descriptor_hash: (previous_lane_block_height > 0).then(|| {
            Hash::new(format!("{}:{}:prev", lane_id.as_u32(), dataspace_id.as_u64()).into_bytes())
        }),
        lane_block_descriptor_hash: Some(Hash::new(b"block-test lane descriptor placeholder")),
        lane_block_descriptor_validator_set: descriptor_validator_set,
        lane_block_descriptor_validator_count: validator_count,
        lane_block_descriptor_min_quorum: min_quorum,
        payload_ownership_hash: Hash::new(b"block-test lane payload placeholder"),
        rbc_instance_hash: Hash::new(b"block-test lane rbc placeholder"),
    };
    let replay_hashes = ownership
        .compute_replay_hashes()
        .expect("lane payload ownership replay hashes compute");
    ownership.subject_hash = replay_hashes.subject_hash;
    ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
    ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
    ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);
    ownership
}

#[test]
fn settlement_finalization_rejects_unbound_evidence() {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let state = test_state(World::new());
    let block = ValidBlock::new_dummy(leader.private_key());
    let mut state_block = state.block(block.as_ref().header());
    let tx_hash = HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::new(
        b"unbound sequential settlement transaction",
    ));
    let mut source_id = [0; Hash::LENGTH];
    source_id.copy_from_slice(tx_hash.as_ref());
    state_block.record_settlement_receipt(
        tx_hash,
        test_settlement::PendingSettlement {
            source_id,
            asset_definition_id: iroha_data_model::asset::AssetDefinitionId::new(
                DomainId::try_new("wonderland", "universal").expect("domain id"),
                "settlement".parse().expect("asset name"),
            ),
            local_amount: test_settlement::quantity_from_micro_units(11),
            xor_due: test_settlement::quantity_from_micro_units(7),
            xor_after_haircut: test_settlement::quantity_from_micro_units(6),
            xor_variance: test_settlement::quantity_from_micro_units(1),
            timestamp_ms: 1,
            liquidity_profile: settlement_router::LiquidityProfile::Tier1,
            volatility_bucket: test_settlement::VolatilityBucket::Stable,
            twap_local_per_xor: Numeric::one(),
            epsilon_bps: 25,
            twap_window_seconds: 60,
            oracle_timestamp_ms: 1,
        },
    );

    let error = ValidBlock::finalize_lane_settlement_evidence(
        block.as_ref(),
        &mut state_block,
        &[],
        &BTreeMap::new(),
    )
    .expect_err("settlement evidence without a routed transaction must fail closed");
    assert!(
        is_execution_context_invalid(&error, &["unbound settlement evidence", "settlement=1"],),
        "unexpected unbound settlement rejection: {error}"
    );
}

fn lane_payload_context_fixture() -> (State, Arc<Kura>, Topology, TimeSource, KeyPair) {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let topology = test_topology_with_keys(std::slice::from_ref(&leader));

    let mut world = World::new();
    insert_consensus_key(
        &mut world,
        "leader",
        &leader,
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    let state = State::new_for_testing(world, Arc::clone(&kura), query);
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);
    let (_, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    (state, kura, topology, time_source, leader)
}
