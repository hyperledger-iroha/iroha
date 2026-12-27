//! A real native boundary, one delayed quorum, and cold recovery with no
//! assignment files. Replacement credentials use a separate signed fixture.
use super::super::tests::{identity, initialized, roster};
use super::*;
use crate::{
    state::{World, WorldReadOnly},
    sumeragi::{
        pq_beacon::{
            ProposalV1, PulseProposalV1,
            test_support::{receipt, replicas},
        },
        test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    },
};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    asset::{AssetBalancePolicy, AssetDefinition},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    isi::Register,
    parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
    },
    sumeragi_finality::{
        pq_beacon::{RoundV1, fixture},
        pq_beacon_parameter_v1,
        test_fixtures::NativeFinalityFixture,
    },
};
use iroha_primitives::numeric::NumericSpec;
use iroha_sumeragi::types::ControlWitness;
use std::num::NonZeroU64;

fn native_boundary() -> (CertifiedTestChain, Vec<u8>, Vec<u8>) {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_key = KeyPair::from_seed(vec![0x51; 32], Algorithm::MlDsa);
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
    let (mut chain, mut replay) = replicas(config, crypto, World::new());
    let instance = chain.instance().0;
    let round = {
        let view = chain.state().view();
        RoundV1::new(
            instance,
            &view.world().consensus_schedule().ready(2).unwrap().epoch,
        )
        .unwrap()
    };
    let freeze = ProposalV1::new(&round, fixture::proposal(&round).deals).unwrap();
    chain.state().stage_pq_freeze(instance, &freeze).unwrap();
    chain.commit_with_control(Some(2_000), vec![], Signers::Quorum, *freeze.control());
    replay.state().stage_pq_freeze(instance, &freeze).unwrap();
    replay.replay_from(&chain).unwrap();
    let before = receipt(&replay);
    let parent = before.block();
    let frozen = round.freeze(parent, freeze.evidence()).unwrap();
    let frame =
        norito::encode_canonical(&fixture::opening(&round, *frozen.parent(), &[0, 1])).unwrap();
    let draw = frozen.verify_opening(&frame).unwrap();
    let control = ControlWitness::try_from_slice(&draw.control()).unwrap();
    let opening = PulseProposalV1::check(&frozen, &control, &frame).unwrap();
    chain
        .state()
        .stage_pq_opening(instance, parent, freeze.evidence(), &opening)
        .unwrap();
    chain.commit_with_control(Some(3_000), vec![], Signers::Quorum, control);
    let pulse = receipt(&chain);
    chain
        .state()
        .stage_pq_election(
            replay.state(),
            parent,
            pulse.block(),
            freeze.evidence(),
            &frame,
        )
        .unwrap();
    chain.commit_at(4_000, vec![]);
    chain.commit_at(5_000, vec![]);
    (chain, freeze.evidence().to_vec(), frame)
}

#[test]
fn authenticated_pq_retention_publishes_the_assignment_and_recovers_it() {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(async { rehearse_retention() });
        })
        .unwrap()
        .join()
        .unwrap();
}

fn rehearse_retention() {
    let root = tempfile::tempdir().unwrap();
    let (chain, freeze, opening) = native_boundary();
    let keys = roster();
    let genesis = initialized(&chain, &keys);
    let mut reader = genesis.clone();
    let path = |i| root.path().join(format!("signer-{i}"));
    let mut publishers = (0..3)
        .map(|i| {
            let signer = PqFinalitySignerV1::create(
                &path(i),
                chain.network_id(),
                &identity(&chain, i),
                keys[i].clone(),
            )
            .unwrap();
            PqFinalityPublisherV1::new(signer, genesis.clone(), BTreeMap::new()).unwrap()
        })
        .collect::<Vec<_>>();
    let view = chain.state().view();
    let mut archived = Vec::new();
    for (height, beacon) in [(2, Some(freeze)), (3, Some(opening)), (4, None), (5, None)] {
        let frames: Vec<_> = publishers
            .iter_mut()
            .map(|worker| {
                let step = worker.step_with_beacon(&view, &[], beacon.clone()).unwrap();
                assert_eq!(step.height, height);
                assert_eq!(step.remaining, Some(2));
                step.local_frame.unwrap()
            })
            .collect();
        let incoming = frames.iter().map(Vec::as_slice).collect::<Vec<_>>();
        for (i, worker) in publishers.iter_mut().enumerate() {
            let decision = worker
                .step_with_beacon(&view, &incoming, beacon.clone())
                .unwrap()
                .finalized
                .unwrap();
            assert_eq!(
                decision.next_keys.as_deref(),
                (height == 4).then(|| genesis.keys())
            );
            if i == 0 {
                reader
                    .verify_with_beacon(
                        &decision.proof,
                        decision.next_keys.as_deref(),
                        &decision.votes,
                        decision.beacon.as_deref(),
                    )
                    .unwrap();
                assert_eq!(reader.tip_digest(), worker.verifier.tip_digest());
            }
        }
        archived.push((frames, beacon));
    }
    drop(publishers);
    let signer = PqFinalitySignerV1::open(&path(0), &identity(&chain, 0), keys[0].clone()).unwrap();
    let mut resumed = PqFinalityPublisherV1::new(signer, genesis.clone(), BTreeMap::new()).unwrap();
    for (frames, beacon) in archived {
        let incoming = frames.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let replay = resumed.step_with_beacon(&view, &incoming, beacon).unwrap();
        assert_eq!(replay.local_frame.is_some(), replay.height == 5);
        assert_eq!(
            replay.finalized.unwrap().next_keys.as_deref(),
            (replay.height == 4).then(|| genesis.keys())
        );
    }
    assert_eq!(resumed.verifier.tip_digest(), reader.tip_digest());
    assert!(resumed.retained.is_none());
}

fn advance(
    verifier: &mut SumeragiPqVerifierV1,
    proof: SumeragiFinalityProof,
    keys: &[KeyPair],
    assigned: Option<&[PublicKey]>,
    beacon: Option<&[u8]>,
) -> VerifiedSumeragiBlock {
    let challenge = verifier
        .challenge_with_beacon(&proof, assigned, beacon)
        .unwrap();
    let votes = keys
        .iter()
        .take(challenge.quorum())
        .enumerate()
        .map(|(i, key)| {
            (
                u8::try_from(i).unwrap(),
                Signature::new(key.private_key(), challenge.message()),
            )
        })
        .collect::<Vec<_>>();
    verifier
        .verify_with_beacon(&proof, assigned, &votes, beacon)
        .unwrap()
}

#[test]
fn a_committed_pq_draw_never_lends_execution_keys_to_a_different_roster() {
    let mut chain = NativeFinalityFixture::start_pq_beacon("pq-retention");
    let keys = roster();
    let assignment: Vec<_> = keys.iter().map(|k| k.public_key().clone()).collect();
    let mut verifier = SumeragiPqVerifierV1::new(
        chain.genesis(),
        chain.network_id(),
        chain.chain_id(),
        chain.genesis_proof().committee.clone(),
        assignment.clone(),
    )
    .unwrap();
    verifier.verify_genesis(chain.genesis_proof()).unwrap();
    for b in [4_u64, 8] {
        let round = chain.pq_beacon_round();
        let freeze = norito::encode_canonical(&fixture::proposal(&round)).unwrap();
        let marker = round.freeze_marker(&freeze).unwrap();
        let block = chain.block_with_submitted_work(chain.next_header());
        let proof = chain.certify_beacon_freeze(block, &marker);
        let frozen = advance(&mut verifier, proof, &keys, None, Some(&freeze));
        assert!(RetainedKeys::after_draw(&frozen, &verifier, &BTreeMap::new()).is_none());
        let parent = *verifier.frozen_beacon().unwrap().parent();
        let opening = norito::encode_canonical(&fixture::opening(&round, parent, &[0, 1])).unwrap();
        let draw = verifier
            .frozen_beacon()
            .unwrap()
            .verify_opening(&opening)
            .unwrap();
        let proof = chain.certify_pq_draw(&draw.control());
        let pulse = advance(&mut verifier, proof, &keys, None, Some(&opening));
        let mut explicit = assignment.clone();
        explicit.swap(0, 1);
        let plans = BTreeMap::from([(b, explicit.clone())]);
        assert!(RetainedKeys::after_draw(&pulse, &verifier, &plans).is_none());
        let retain = RetainedKeys::after_draw(&pulse, &verifier, &BTreeMap::new()).unwrap();
        let [boundary, successor] = chain.certify_pq_boundary(&draw, (b == 4).then_some(4));
        let candidate = verifier.challenge(&boundary, Some(&assignment)).unwrap();
        if b == 4 {
            retain.check(&candidate).unwrap();
            advance(&mut verifier, boundary, &keys, Some(&assignment), None);
            advance(&mut verifier, successor, &keys, None, None);
        } else {
            assert!(matches!(
                retain.check(&candidate),
                Err(PqPublisherErrorV1::Transition)
            ));
            let mut reordered = boundary.clone();
            reordered.committee.swap(0, 1);
            assert!(verifier.challenge(&reordered, Some(&assignment)).is_err());
            advance(&mut verifier, boundary, &keys, Some(&explicit), None);
            let mut new_voters = keys.clone();
            new_voters.swap(0, 1);
            advance(&mut verifier, successor, &new_voters, None, None);
            assert_eq!(verifier.keys(), explicit.as_slice());
        }
    }
}
