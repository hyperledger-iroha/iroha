//! Native execution, durable receipts and independent cold replay. The synthetic
//! inputs are the four validators' keys and their publicly known ceremony rows.

use super::*;
use crate::{
    block::{BlockValidationError, ValidBlock},
    state::{StateReadOnly, World, WorldReadOnly},
    sumeragi::{
        certified_chain::SuccessorContextPreparation,
        epoch_beacon::producer::{NativeBeaconError, NativeBeaconProducer, NativeControlFailure},
        pq_beacon::test_support::{control, receipt, replicas},
        test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    },
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    asset::{AssetBalancePolicy, AssetDefinition},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    isi::Register,
    parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
    },
    sumeragi_finality::pq_beacon_parameter_v1,
};
use iroha_primitives::numeric::NumericSpec;
use std::num::NonZeroU64;

fn native_replicas() -> (CertifiedTestChain, CertifiedTestChain) {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    let key = KeyPair::from_seed(vec![0x51; 32], Algorithm::MlDsa);
    config.genesis_key = key;
    config.validator_keys = Some(fixture::validators());
    config.consensus_mode = SumeragiConsensusMode::Npos;
    let policy = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(4).unwrap(),
        max_validators: 4,
        finality_margin_blocks: 1,
        evidence_horizon_blocks: 4,
        activation_lag_blocks: 1,
        slashing_delay_blocks: 4,
        ..Default::default()
    };
    config.genesis_instructions.push(
        Register::asset_definition(AssetDefinition::new(
            policy.xor_asset_definition_id.clone(),
            "Network XOR",
            NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    );
    config.genesis_parameters.extend([
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            policy.epoch_length_blocks,
        )),
        Parameter::Custom(policy.into_custom_parameter()),
        Parameter::Custom(pq_beacon_parameter_v1()),
    ]);
    let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
    replicas(config, crypto, World::new())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_pq_freeze_replay_and_opening_without_threshold_custody() {
    let (mut chain, mut replay) = native_replicas();
    let instance = chain.instance().0;
    let mut producer = NativeBeaconProducer::new(chain.instance(), None, None);
    let round = {
        let view = chain.state().view();
        let current = &view.world().consensus_schedule().ready(2).unwrap().epoch;
        RoundV1::new(instance, current).unwrap()
    };
    let freeze = ProposalV1::new(&round, fixture::proposal(&round).deals).unwrap();
    assert!(matches!(
        control(&chain, &mut producer),
        Err(NativeBeaconError::AwaitingShares { height: 2 })
    ));
    let proposal = chain.proposal(Some(2_000), vec![]);
    let body = chain.author_proposal(proposal.clone(), *freeze.control());
    let mut context = SuccessorContextPreparation::default();
    let check = |context: &mut SuccessorContextPreparation| {
        ValidBlock::native_header_source(
            &proposal,
            chain.state(),
            body.header(),
            body.payload().as_slice(),
            context,
        )
    };
    assert!(matches!(
        check(&mut context),
        Err(BlockValidationError::PqBeaconPending)
    ));
    chain.state().stage_pq_freeze(instance, &freeze).unwrap();
    check(&mut context).unwrap();
    let marker = control(&chain, &mut producer).unwrap();
    assert_eq!(marker, *freeze.control());
    chain.commit_proposal(proposal, Signers::Quorum, marker);
    assert!(chain.state().stage_pq_freeze(instance, &freeze).is_err());
    replay.state().stage_pq_freeze(instance, &freeze).unwrap();
    replay.replay_from(&chain).unwrap();
    let before = receipt(&replay);
    let parent = before.block();
    assert_eq!(parent.result(), receipt(&chain).block().result());
    let frozen = round.freeze(parent, freeze.evidence()).unwrap();
    let rows = fixture::opening(&round, *frozen.parent(), &[0, 2]);
    let frame = norito::encode_canonical(&rows).unwrap();
    let draw = frozen.verify_opening(&frame).unwrap();
    let witness = ControlWitness::try_from_slice(&draw.control()).unwrap();
    let opening = PulseProposalV1::check(&frozen, &witness, &frame).unwrap();
    assert!(matches!(
        control(&chain, &mut producer),
        Err(NativeBeaconError::AwaitingShares { height: 3 })
    ));
    chain
        .state()
        .stage_pq_opening(instance, parent, freeze.evidence(), &opening)
        .unwrap();
    let pulse = control(&chain, &mut producer).unwrap();
    assert_eq!(pulse, witness);
    chain.commit_with_control(Some(3_000), vec![], Signers::Quorum, pulse);
    let after = receipt(&chain);
    assert_eq!(frozen.verify_pulse(after.block(), &frame).unwrap(), draw);
    assert!(after.block().commitment().beacon.is_none());
    let pending = control(&chain, &mut producer).unwrap_err();
    assert!(matches!(
        pending,
        NativeBeaconError::AwaitingElection { height: 4 }
    ));
    assert_eq!(
        pending.local_classification(),
        NativeControlFailure::Retryable
    );
    assert!(
        chain
            .state()
            .stage_pq_election(
                chain.state(),
                parent,
                after.block(),
                freeze.evidence(),
                &frame
            )
            .is_err()
    );
    chain
        .state()
        .stage_pq_election(
            replay.state(),
            parent,
            after.block(),
            freeze.evidence(),
            &frame,
        )
        .unwrap();
    // A proposal that never reaches the writer must not spend the draw.
    // An allocation refusal during materialization cannot consume it either.
    let state = chain.state();
    let tip = state.view().native_execution_tip().unwrap();
    let generation = state.state_view_generation();
    let election = &state.pq_beacon_staging;
    assert!(
        election
            .prepare_election(tip, generation, &AllocationBudget::new(1))
            .is_err()
    );
    assert!(
        election
            .prepare_election(
                tip,
                generation.wrapping_add(2),
                &state.ivm_execution_budget()
            )
            .unwrap()
            .is_none()
    );
    let first = election
        .prepare_election(tip, generation, &state.ivm_execution_budget())
        .unwrap()
        .unwrap();
    assert_eq!(first.boundary().next.leader_seed, draw.leader_seed());
    state
        .stage_retained_pq_election(parent, after.block(), freeze.evidence(), &frame)
        .unwrap();
    let second = election
        .prepare_election(tip, generation, &state.ivm_execution_budget())
        .unwrap()
        .unwrap();
    assert_eq!(first.boundary(), second.boundary());
    drop((first, second));
    let boundary = control(&chain, &mut producer).unwrap();
    assert!(boundary.is_empty());
    chain.commit_with_control(Some(4_000), vec![], Signers::Quorum, boundary);
    let finality = receipt(&chain);
    let decision = finality
        .block()
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .unwrap();
    assert_eq!(decision.next.leader_seed, draw.leader_seed());
    let state = chain.state();
    let budget = state.ivm_execution_budget();
    let before = budget.reserved_bytes();
    state.pq_beacon_staging.retire_before(4);
    assert!(!state.pq_beacon_staging.has_election(tip, generation));
    assert!(budget.reserved_bytes() < before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn locked_freeze_survives_a_different_valid_proposal_and_inbox_removal() {
    use crate::sumeragi::finality::pq::archive::{beacon_name, publish_beacon};
    use iroha_fs::PrivateDirectory;
    let (chain, _replica) = native_replicas();
    let scratch = tempfile::tempdir().unwrap();
    let inbox = PrivateDirectory::open_or_create(scratch.path().join("input")).unwrap();
    let archive = PrivateDirectory::open_or_create(scratch.path().join("committed")).unwrap();
    chain
        .state()
        .attach_pq_beacon_inbox(inbox.retain().unwrap(), archive.retain().unwrap())
        .unwrap();
    let instance = chain.instance().0;
    let round = {
        let view = chain.state().view();
        RoundV1::new(
            instance,
            &view.world().consensus_schedule().ready(2).unwrap().epoch,
        )
        .unwrap()
    };
    let original = ProposalV1::new(&round, fixture::proposal(&round).deals).unwrap();
    let mut next = fixture::proposal(&round).deals;
    let keys = fixture::validators();
    let (table, rows) = round
        .distribute(0, &vec![[91; 48]; round.entropy_words()])
        .unwrap();
    let sign = |seat: usize, challenge: &[u8]| {
        iroha_crypto::Signature::try_new(keys[seat].private_key(), challenge)
            .unwrap()
            .payload()
            .to_vec()
    };
    next[0].signature = sign(0, &round.deal_message(&table).unwrap());
    for r in &mut next[0].receipts {
        let seat = usize::from(r.seat);
        r.signature = sign(seat, &round.receipt_message(&table, &rows[seat]).unwrap());
    }
    next[0].commitment = table;
    let replacement = ProposalV1::new(&round, next).unwrap();
    assert_ne!(original.control(), replacement.control());
    let proposal = chain.proposal(Some(2_000), vec![]);
    let authenticate = |candidate: &ProposalV1| {
        let body = chain.author_proposal(proposal.clone(), *candidate.control());
        ValidBlock::native_header_source(
            &proposal,
            chain.state(),
            body.header(),
            body.payload().as_slice(),
            &mut SuccessorContextPreparation::default(),
        )
        .map(|_| ())
    };
    publish_beacon(&inbox, 2, original.evidence()).unwrap();
    authenticate(&original).unwrap();
    assert!(matches!(
        authenticate(&replacement),
        Err(BlockValidationError::PqBeaconPending)
    ));
    assert!(inbox.remove_private(beacon_name(2)).unwrap());
    publish_beacon(&inbox, 2, replacement.evidence()).unwrap();
    authenticate(&replacement).unwrap();
    assert!(inbox.remove_private(beacon_name(2)).unwrap());
    authenticate(&original).unwrap();
    authenticate(&replacement).unwrap();
    assert!(archive.read_optional(beacon_name(2), 1).unwrap().is_none());
}
