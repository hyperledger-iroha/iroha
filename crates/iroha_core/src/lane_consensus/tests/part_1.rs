use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use iroha_crypto::{Hash, HashOf, KeyPair, PublicKey, bls_normal_pop_prove};
use iroha_data_model::{
    account::AccountId,
    block::{
        Header as BlockHeader,
        consensus::{LaneBlockDescriptorV1, LaneBlockProposalPayloadHintV1, LaneBlockProposalV1},
    },
    consensus::VALIDATOR_SET_HASH_VERSION_V1,
    isi::InstructionBox,
    nexus::{DataSpaceId, LaneId},
    transaction::signed::{ExecutionStep, TransactionEntrypoint},
    trigger::time::TimeTriggerEntrypoint,
};
use iroha_primitives::const_vec::ConstVec;

use super::*;

fn checked_bls_keypair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
        .expect("generate checked lane block BLS fixture keypair")
}

fn checked_ed25519_keypair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("generate checked lane block Ed25519 fixture keypair")
}

fn peer(keypair: &KeyPair) -> PeerId {
    PeerId::new(keypair.public_key().clone())
}

fn signed_vote(body: &LaneBlockVoteBodyV1, keypair: &KeyPair) -> LaneBlockVoteV1 {
    let signature = Signature::try_new(keypair.private_key(), &body.signature_preimage())
        .expect("checked lane block fixture signature");
    signature
        .verify(keypair.public_key(), &body.signature_preimage())
        .expect("checked lane block fixture signature verifies");
    LaneBlockVoteV1 {
        body: body.clone(),
        payload_availability_vote: None,
        signer: peer(keypair),
        bls_signature: signature.payload().to_vec(),
    }
}

fn signer_pops(keypairs: &[KeyPair]) -> BTreeMap<PublicKey, Vec<u8>> {
    keypairs
        .iter()
        .map(|keypair| {
            (
                keypair.public_key().clone(),
                bls_normal_pop_prove(keypair.private_key())
                    .expect("checked lane block fixture PoP"),
            )
        })
        .collect()
}

fn assert_session_inserted(outcome: Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError>) {
    assert_eq!(outcome, Ok(LaneBlockSessionInsertOutcome::Inserted));
}

fn assert_session_duplicate(outcome: Result<LaneBlockSessionInsertOutcome, LaneBlockSessionError>) {
    assert_eq!(outcome, Ok(LaneBlockSessionInsertOutcome::Duplicate));
}

fn lane_drain_fixture(keypairs: &[KeyPair]) -> (LaneDrainCertificateBodyV1, Vec<PeerId>) {
    let mut validator_set = keypairs.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let validator_count = u32::try_from(validator_set.len()).expect("fixture count fits");
    let min_quorum = u32::try_from(crate::sumeragi::network_topology::commit_quorum_from_len(
        validator_set.len(),
    ))
    .expect("fixture quorum fits");
    (
        LaneDrainCertificateBodyV1 {
            version: 1,
            intent: LaneDrainIntentV1 {
                version: 1,
                chain_id_digest: Hash::new(b"lane-drain-chain"),
                lane_id: LaneId::new(7),
                dataspace_id: DataSpaceId::new(9),
                lane_incarnation: Hash::new(b"lane-drain-incarnation"),
                close_global_height: 41,
                initial_frontier: LaneDrainFrontierV1::ordinary(
                    LaneId::new(7),
                    DataSpaceId::new(9),
                    Hash::new(b"lane-drain-incarnation"),
                    3,
                    Some(Hash::new(b"lane-drain-initial-tip")),
                ),
                validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
                validator_set_hash: HashOf::new(&validator_set),
                validator_set: validator_set.clone(),
                validator_count,
                min_quorum,
            },
            final_frontier: LaneDrainFrontierV1::ordinary(
                LaneId::new(7),
                DataSpaceId::new(9),
                Hash::new(b"lane-drain-incarnation"),
                5,
                Some(Hash::new(b"lane-drain-final-tip")),
            ),
        },
        validator_set,
    )
}

fn native_drain_frontier_fixture() -> LaneDrainFrontierV1 {
    LaneDrainFrontierV1 {
        version: LaneDrainFrontierV1::VERSION,
        lane_id: LaneId::new(7),
        dataspace_id: DataSpaceId::new(9),
        lane_incarnation: Hash::new(b"lane-drain-incarnation"),
        lane_block_height: 5,
        lane_block_descriptor_hash: Some(Hash::new(b"lane-drain-final-tip")),
        native_application: Some(iroha_data_model::merge::LaneDrainNativeFrontierEvidenceV1 {
            version: 1,
            participant_view: 3,
            predecessor_height: 4,
            predecessor_descriptor_hash: Some(Hash::new(b"lane-drain-native-predecessor")),
            participant_proposal_hash: Hash::new(b"lane-drain-native-proposal"),
            participant_settlement_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"lane-drain-native-settlement",
            )),
            source_count: 2,
            application_block_height: 51,
            application_block_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"lane-drain-native-application-block",
            )),
            executed_block_wire_hash: Hash::new(b"lane-drain-native-executed-wire"),
            finality_artifact_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"lane-drain-native-finality",
            )),
            application_manifest_root: Hash::new(b"lane-drain-native-manifest-root"),
            application_manifest_leaf_count: 2,
            application_manifest_leaf_index: 1,
            manifest_artifact_hash: Hash::new(b"lane-drain-native-manifest-artifact"),
            receipt_artifact_hash: Hash::new(b"lane-drain-native-receipt-artifact"),
            latest_index_artifact_hash: Hash::new(b"lane-drain-native-latest-index"),
        }),
        unresolved_evidence_root: lane_drain_empty_unresolved_evidence_root(),
    }
}

#[test]
fn lane_drain_native_frontier_fails_closed_on_route_evidence_or_unresolved_drift() {
    let keys = [
        checked_bls_keypair(91),
        checked_bls_keypair(92),
        checked_bls_keypair(93),
        checked_bls_keypair(94),
    ];
    let (mut body, _) = lane_drain_fixture(&keys);
    body.final_frontier = native_drain_frontier_fixture();
    validate_lane_drain_certificate_body(&body).expect("valid Native-derived drain frontier");

    let without_native = {
        let mut changed = body.clone();
        changed.final_frontier.native_application = None;
        changed
    };
    assert_ne!(
        body.signature_preimage(),
        without_native.signature_preimage(),
        "missing Native evidence must change the committee-signed body"
    );

    let mut changed = body.clone();
    changed.final_frontier.lane_incarnation = Hash::new(b"stale-drain-incarnation");
    assert_eq!(
        validate_lane_drain_certificate_body(&changed),
        Err(LaneDrainCertificateError::FrontierRouteMismatch)
    );

    changed = body.clone();
    changed
        .final_frontier
        .native_application
        .as_mut()
        .expect("Native fixture")
        .manifest_artifact_hash = Hash::prehashed([0; Hash::LENGTH]);
    assert_eq!(
        validate_lane_drain_certificate_body(&changed),
        Err(LaneDrainCertificateError::InvalidFrontierEvidence)
    );

    changed = body;
    changed.final_frontier.unresolved_evidence_root = Hash::new(b"unresolved-lane-work");
    assert_eq!(
        validate_lane_drain_certificate_body(&changed),
        Err(LaneDrainCertificateError::UnresolvedEvidence)
    );
}

#[test]
fn lane_drain_certificate_aggregates_exact_quorum_and_verifies_after_restart() {
    let keys = [
        checked_bls_keypair(101),
        checked_bls_keypair(102),
        checked_bls_keypair(103),
        checked_bls_keypair(104),
    ];
    let (body, validator_set) = lane_drain_fixture(&keys);
    let votes = keys[..3]
        .iter()
        .map(|keypair| {
            LaneDrainVoteV1::new_signed(body.clone(), peer(keypair), keypair.private_key())
                .expect("valid drain vote")
        })
        .collect::<Vec<_>>();
    let certificate = aggregate_lane_drain_votes(body.clone(), validator_set.clone(), &votes)
        .expect("valid drain certificate");

    validate_lane_drain_certificate(&certificate)
        .expect("self-contained certificate verifies after restart");
    assert_eq!(certificate.body, body);
    assert_eq!(certificate.validator_set, validator_set);
    assert_eq!(certificate.signer_proofs.len(), 3);
    assert_eq!(
        certificate
            .signers_bitmap
            .iter()
            .map(|byte| byte.count_ones())
            .sum::<u32>(),
        3
    );

    let encoded = certificate.encode();
    let decoded = LaneDrainCertificateV1::decode(&mut encoded.as_slice())
        .expect("drain certificate round-trips");
    validate_lane_drain_certificate(&decoded).expect("round-tripped drain certificate verifies");
}

#[test]
fn lane_drain_vote_state_accepts_strictly_higher_frontier_refresh() {
    let keys = [
        checked_bls_keypair(111),
        checked_bls_keypair(112),
        checked_bls_keypair(113),
        checked_bls_keypair(114),
    ];
    let (body, _) = lane_drain_fixture(&keys);
    let signer = &keys[0];
    let now = Instant::now();
    let mut state = LaneDrainVoteState::new();
    state.retain_body(Some(body.clone()));
    let initial_vote =
        LaneDrainVoteV1::new_signed(body.clone(), peer(signer), signer.private_key())
            .expect("valid initial drain vote");
    assert_eq!(state.insert_vote(initial_vote, now), Ok(true));

    let mut advanced = body;
    advanced.final_frontier.lane_block_height += 1;
    advanced.final_frontier.lane_block_descriptor_hash =
        Some(Hash::new(b"advanced-drain-frontier"));
    state.retain_body(Some(advanced.clone()));
    let refreshed_vote =
        LaneDrainVoteV1::new_signed(advanced.clone(), peer(signer), signer.private_key())
            .expect("valid refreshed drain vote");

    assert_eq!(
        state.insert_vote(refreshed_vote.clone(), now + Duration::from_secs(1)),
        Ok(true)
    );
    assert_eq!(state.active_body(), Some(&advanced));
    assert_eq!(
        state.votes().get(&refreshed_vote.signer),
        Some(&refreshed_vote)
    );
    assert!(state.remote_equivocators.is_empty());
}

#[test]
fn lane_drain_vote_state_quarantines_off_body_same_or_lower_frontier_conflicts() {
    let keys = [
        checked_bls_keypair(121),
        checked_bls_keypair(122),
        checked_bls_keypair(123),
        checked_bls_keypair(124),
    ];
    let (body, _) = lane_drain_fixture(&keys);
    let signer = &keys[0];

    for (conflicting_height, conflicting_hash) in [
        (
            body.final_frontier.lane_block_height,
            b"same-height-drift".as_slice(),
        ),
        (
            body.final_frontier.lane_block_height - 1,
            b"lower-frontier-regression".as_slice(),
        ),
    ] {
        let now = Instant::now();
        let mut state = LaneDrainVoteState::new();
        state.retain_body(Some(body.clone()));
        let initial_vote =
            LaneDrainVoteV1::new_signed(body.clone(), peer(signer), signer.private_key())
                .expect("valid initial drain vote");
        assert_eq!(state.insert_vote(initial_vote.clone(), now), Ok(true));

        let mut conflict = body.clone();
        conflict.final_frontier.lane_block_height = conflicting_height;
        conflict.final_frontier.lane_block_descriptor_hash = Some(Hash::new(conflicting_hash));
        let conflicting_vote =
            LaneDrainVoteV1::new_signed(conflict, peer(signer), signer.private_key())
                .expect("structurally valid conflicting drain vote");
        assert_eq!(
            state.insert_vote(conflicting_vote, now + Duration::from_secs(1)),
            Err("signer equivocated or regressed across drain bodies")
        );
        assert!(state.votes().is_empty());

        state.retain_body(Some(body.clone()));
        assert_eq!(
            state.insert_vote(initial_vote, now + Duration::from_secs(2)),
            Err("signer already equivocated for this drain intent")
        );
        assert!(state.votes().is_empty());
    }
}

#[test]
fn lane_drain_vote_state_reaches_exact_quorum() {
    let keys = [
        checked_bls_keypair(131),
        checked_bls_keypair(132),
        checked_bls_keypair(133),
        checked_bls_keypair(134),
    ];
    let (body, validator_set) = lane_drain_fixture(&keys);
    let now = Instant::now();
    let mut state = LaneDrainVoteState::new();
    state.retain_body(Some(body.clone()));

    for (offset, signer) in keys[..2].iter().enumerate() {
        let vote = LaneDrainVoteV1::new_signed(body.clone(), peer(signer), signer.private_key())
            .expect("valid under-quorum drain vote");
        assert_eq!(
            state.insert_vote(
                vote,
                now + Duration::from_secs(u64::try_from(offset).expect("offset fits")),
            ),
            Ok(true)
        );
    }
    let under_quorum = state.votes().values().cloned().collect::<Vec<_>>();
    assert_eq!(
        aggregate_lane_drain_votes(body.clone(), validator_set.clone(), &under_quorum),
        Err(LaneDrainCertificateError::QuorumNotMet)
    );

    let quorum_vote =
        LaneDrainVoteV1::new_signed(body.clone(), peer(&keys[2]), keys[2].private_key())
            .expect("valid quorum drain vote");
    assert_eq!(
        state.insert_vote(quorum_vote, now + Duration::from_secs(2)),
        Ok(true)
    );
    let quorum_votes = state.votes().values().cloned().collect::<Vec<_>>();
    let certificate = aggregate_lane_drain_votes(body, validator_set, &quorum_votes)
        .expect("exact quorum seals a drain certificate");
    state.set_certificate(certificate.clone());
    assert_eq!(state.certificate(), Some(&certificate));
}

#[test]
fn lane_drain_vote_recipients_union_committees_and_exclude_local_peer() {
    let keys = (141_u8..=145).map(checked_bls_keypair).collect::<Vec<_>>();
    let peers = keys.iter().map(peer).collect::<Vec<_>>();
    let local_peer = &peers[0];
    let lane_committee = vec![peers[0].clone(), peers[1].clone(), peers[2].clone()];
    let global_committee = vec![
        peers[2].clone(),
        peers[3].clone(),
        peers[0].clone(),
        peers[4].clone(),
        peers[3].clone(),
    ];
    let expected = lane_committee
        .iter()
        .chain(&global_committee)
        .filter(|peer| *peer != local_peer)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    assert_eq!(
        lane_drain_vote_recipients(&lane_committee, &global_committee, local_peer),
        expected
    );
}

#[test]
fn lane_drain_vote_maximum_committee_fits_control_plane_envelope() {
    let keys = (0..MAX_LANE_BLOCK_VALIDATORS)
        .map(|index| {
            checked_bls_keypair(u8::try_from(index + 1).expect("one-based validator index fits"))
        })
        .collect::<Vec<_>>();
    let (body, _) = lane_drain_fixture(&keys);
    let vote = LaneDrainVoteV1::new_signed(body, peer(&keys[0]), keys[0].private_key())
        .expect("maximum-committee drain vote is valid");
    let encoded = norito::to_bytes(&vote).expect("drain vote encodes");
    assert!(
        encoded.len() <= MAX_LANE_DRAIN_VOTE_BYTES,
        "maximum-committee drain vote uses {} bytes, above its {}-byte envelope",
        encoded.len(),
        MAX_LANE_DRAIN_VOTE_BYTES
    );
}

#[test]
fn lane_drain_certificate_maximum_committee_fits_persisted_envelope() {
    let keys = (0..MAX_LANE_BLOCK_VALIDATORS)
        .map(|index| {
            checked_bls_keypair(u8::try_from(index + 1).expect("one-based validator index fits"))
        })
        .collect::<Vec<_>>();
    let (body, validator_set) = lane_drain_fixture(&keys);
    let quorum = usize::try_from(body.intent.min_quorum).expect("fixture quorum fits");
    let votes = keys
        .iter()
        .take(quorum)
        .map(|keypair| {
            LaneDrainVoteV1::new_signed(body.clone(), peer(keypair), keypair.private_key())
                .expect("maximum-committee drain vote is valid")
        })
        .collect::<Vec<_>>();
    let certificate = aggregate_lane_drain_votes(body, validator_set, &votes)
        .expect("maximum-committee drain certificate is valid");
    let encoded = norito::to_bytes(&certificate).expect("drain certificate encodes");

    assert!(
        encoded.len() <= MAX_LANE_DRAIN_CERTIFICATE_BYTES,
        "maximum-committee drain certificate uses {} bytes, above its {}-byte envelope",
        encoded.len(),
        MAX_LANE_DRAIN_CERTIFICATE_BYTES
    );
    validate_lane_drain_certificate(&certificate)
        .expect("maximum-committee certificate verifies from its own evidence");
}

#[test]
fn lane_drain_certificate_rejects_forgery_downgrade_and_conflicting_votes() {
    let keys = [
        checked_bls_keypair(111),
        checked_bls_keypair(112),
        checked_bls_keypair(113),
        checked_bls_keypair(114),
    ];
    let (body, validator_set) = lane_drain_fixture(&keys);
    let votes = keys[..3]
        .iter()
        .map(|keypair| {
            LaneDrainVoteV1::new_signed(body.clone(), peer(keypair), keypair.private_key())
                .expect("valid drain vote")
        })
        .collect::<Vec<_>>();
    let certificate = aggregate_lane_drain_votes(body.clone(), validator_set.clone(), &votes)
        .expect("valid drain certificate");

    let mut forged_bodies = Vec::new();
    let mut forged = certificate.clone();
    forged.body.intent.chain_id_digest = Hash::new(b"wrong-chain");
    forged_bodies.push(forged);
    let mut forged = certificate.clone();
    forged.body.intent.lane_id = LaneId::new(8);
    forged.body.intent.initial_frontier.lane_id = LaneId::new(8);
    forged.body.final_frontier.lane_id = LaneId::new(8);
    forged_bodies.push(forged);
    let mut forged = certificate.clone();
    forged.body.intent.dataspace_id = DataSpaceId::new(10);
    forged.body.intent.initial_frontier.dataspace_id = DataSpaceId::new(10);
    forged.body.final_frontier.dataspace_id = DataSpaceId::new(10);
    forged_bodies.push(forged);
    let mut forged = certificate.clone();
    forged.body.intent.lane_incarnation = Hash::new(b"wrong-incarnation");
    forged.body.intent.initial_frontier.lane_incarnation = Hash::new(b"wrong-incarnation");
    forged.body.final_frontier.lane_incarnation = Hash::new(b"wrong-incarnation");
    forged_bodies.push(forged);
    let mut forged = certificate.clone();
    forged.body.intent.close_global_height = 42;
    forged_bodies.push(forged);
    let mut forged = certificate.clone();
    forged.body.final_frontier.lane_block_descriptor_hash = Some(Hash::new(b"wrong-final-tip"));
    forged_bodies.push(forged);
    for forged in forged_bodies {
        assert_eq!(
            validate_lane_drain_certificate(&forged),
            Err(LaneDrainCertificateError::InvalidAggregateSignature),
            "every consensus-field mutation must invalidate the aggregate signature"
        );
    }

    let mut wrong_committee = certificate.clone();
    wrong_committee
        .validator_set
        .pop()
        .expect("certificate carries the four-validator committee");
    assert_eq!(
        validate_lane_drain_certificate(&wrong_committee),
        Err(LaneDrainCertificateError::InvalidValidatorSet)
    );

    let mut under_quorum = certificate.clone();
    let removed_index = usize::try_from(
        under_quorum
            .signer_proofs
            .pop()
            .expect("three signer proofs")
            .signer,
    )
    .expect("signer index fits");
    under_quorum.signers_bitmap[removed_index / 8] &= !(1_u8 << (removed_index % 8));
    assert_eq!(
        validate_lane_drain_certificate(&under_quorum),
        Err(LaneDrainCertificateError::QuorumNotMet)
    );

    let mut padded = certificate.clone();
    padded.signers_bitmap[0] |= 1_u8 << 7;
    assert_eq!(
        validate_lane_drain_certificate(&padded),
        Err(LaneDrainCertificateError::InvalidBitmap)
    );

    let mut oversized_vote = votes[0].clone();
    oversized_vote.bls_signature = vec![0_u8; MAX_LANE_DRAIN_VOTE_BYTES];
    assert_eq!(
        oversized_vote.validate_ingress(),
        Err(LaneDrainCertificateError::VoteTooLarge)
    );
    let mut forged_pop = votes[0].clone();
    forged_pop.proof_of_possession[0] ^= 0x80;
    assert_eq!(
        forged_pop.validate_ingress(),
        Err(LaneDrainCertificateError::InvalidProofOfPossession)
    );

    assert_eq!(
        aggregate_lane_drain_votes(
            body.clone(),
            validator_set.clone(),
            &[votes[0].clone(), votes[0].clone(), votes[1].clone()],
        ),
        Err(LaneDrainCertificateError::DuplicateSigner)
    );
    let mut conflicting_vote = votes[2].clone();
    conflicting_vote.body.final_frontier.lane_block_height = 6;
    conflicting_vote
        .body
        .final_frontier
        .lane_block_descriptor_hash = Some(Hash::new(b"conflicting-final-tip"));
    assert_eq!(
        aggregate_lane_drain_votes(
            body,
            validator_set,
            &[votes[0].clone(), votes[1].clone(), conflicting_vote],
        ),
        Err(LaneDrainCertificateError::BodyMismatch)
    );

    let (mut malformed, _) = lane_drain_fixture(&keys);
    malformed.final_frontier.lane_block_height = 0;
    assert_eq!(
        validate_lane_drain_certificate_body(&malformed),
        Err(LaneDrainCertificateError::FrontierRegression)
    );
    malformed.final_frontier.lane_block_height = 5;
    malformed.final_frontier.lane_block_descriptor_hash = None;
    assert_eq!(
        validate_lane_drain_certificate_body(&malformed),
        Err(LaneDrainCertificateError::FrontierHashMismatch)
    );
    let (mut noncanonical_committee, _) = lane_drain_fixture(&keys);
    noncanonical_committee.intent.validator_set.swap(0, 1);
    noncanonical_committee.intent.validator_set_hash =
        HashOf::new(&noncanonical_committee.intent.validator_set);
    assert_eq!(
        validate_lane_drain_certificate_body(&noncanonical_committee),
        Err(LaneDrainCertificateError::InvalidIntent)
    );
}

fn aligned_validator_pops(validator_set: &[PeerId], keypairs: &[KeyPair]) -> Vec<Vec<u8>> {
    validator_set
        .iter()
        .map(|validator| {
            let keypair = keypairs
                .iter()
                .find(|keypair| keypair.public_key() == validator.public_key())
                .expect("fixture validator keypair");
            bls_normal_pop_prove(keypair.private_key()).expect("checked lane block fixture PoP")
        })
        .collect()
}

fn signed_autonomous_prepare_vote(
    payload: &LaneExecutablePayloadV1,
    current_proposal: &LaneBlockProposalV1,
    chain_id_hash: Hash,
    epoch: u64,
    keypair: &KeyPair,
    all_keypairs: &[KeyPair],
) -> LaneBlockVoteV1 {
    let body = current_proposal.vote_body(CertPhase::Prepare);
    let mut vote = signed_vote(&body, keypair);
    let availability_body =
        lane_payload_availability_body(payload, current_proposal, chain_id_hash, epoch)
            .expect("fixture availability body");
    vote.payload_availability_vote = Some(
        LanePayloadAvailabilityVoteV1::new_signed(
            availability_body,
            peer(keypair),
            aligned_validator_pops(&current_proposal.descriptor.validator_set, all_keypairs),
            keypair.private_key(),
        )
        .expect("fixture READY vote"),
    );
    vote
}

fn signed_autonomous_prepare_votes(
    payload: &LaneExecutablePayloadV1,
    current_proposal: &LaneBlockProposalV1,
    chain_id_hash: Hash,
    epoch: u64,
    keypairs: &[KeyPair; 3],
) -> [LaneBlockVoteV1; 3] {
    std::array::from_fn(|index| {
        signed_autonomous_prepare_vote(
            payload,
            current_proposal,
            chain_id_hash,
            epoch,
            &keypairs[index],
            keypairs,
        )
    })
}

fn vote_body(validator_set: &[PeerId]) -> LaneBlockVoteBodyV1 {
    LaneBlockVoteBodyV1 {
        phase: CertPhase::Prepare,
        lane_id: LaneId::new(7),
        dataspace_id: DataSpaceId::new(11),
        lane_incarnation: Hash::new(b"lane-consensus-fixture-incarnation"),
        proposal_height: 13,
        lane_block_height: 13,
        lane_block_view: 2,
        proposal_hash: Hash::prehashed([0x31; Hash::LENGTH]),
        descriptor_hash: Hash::prehashed([0x32; Hash::LENGTH]),
        subject_hash: Hash::prehashed([0x33; Hash::LENGTH]),
        payload_ownership_hash: Hash::prehashed([0x34; Hash::LENGTH]),
        rbc_instance_hash: Hash::prehashed([0x35; Hash::LENGTH]),
        accepted_candidate_indices: vec![2, 0],
        accepted_transaction_hashes: vec![
            Hash::prehashed([0x36; Hash::LENGTH]),
            Hash::prehashed([0x37; Hash::LENGTH]),
        ],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set.to_vec()),
        validator_count: u32::try_from(validator_set.len()).expect("validator count fits"),
        min_quorum: u32::try_from(crate::sumeragi::network_topology::commit_quorum_from_len(
            validator_set.len(),
        ))
        .expect("fixture quorum fits"),
        qc_mode_tag: "permissioned:lane:7:dataspace:11".to_string(),
    }
}

fn lane_block_proposal(validator_set: &[PeerId]) -> LaneBlockProposalV1 {
    let mut descriptor = LaneBlockDescriptorV1 {
        lane_id: LaneId::new(7),
        dataspace_id: DataSpaceId::new(11),
        lane_incarnation: Hash::new(b"lane-consensus-fixture-incarnation"),
        proposal_height: 13,
        previous_lane_block_height: 12,
        previous_lane_block_descriptor_hash: Some(Hash::prehashed([0x20; Hash::LENGTH])),
        lane_block_height: 13,
        lane_block_view: 2,
        subject_hash: Hash::prehashed([0x23; Hash::LENGTH]),
        payload_ownership_hash: Hash::prehashed([0x24; Hash::LENGTH]),
        rbc_instance_hash: Hash::prehashed([0x25; Hash::LENGTH]),
        accepted_candidate_indices: vec![3, 1],
        accepted_transaction_hashes: vec![
            Hash::prehashed([0x26; Hash::LENGTH]),
            Hash::prehashed([0x27; Hash::LENGTH]),
        ],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set.to_vec()),
        validator_set: validator_set.to_vec(),
        validator_count: u32::try_from(validator_set.len()).expect("fixture validator count"),
        min_quorum: u32::try_from(crate::sumeragi::network_topology::commit_quorum_from_len(
            validator_set.len(),
        ))
        .expect("fixture quorum fits"),
        qc_mode_tag: "permissioned:lane:7:dataspace:11".to_string(),
        descriptor_hash: Hash::prehashed([0x00; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0x00; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn two_validator_set() -> ([KeyPair; 2], Vec<PeerId>) {
    let keys = [checked_bls_keypair(1), checked_bls_keypair(2)];
    let mut validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    (keys, validator_set)
}

fn two_validator_proposal() -> ([KeyPair; 2], Vec<PeerId>, LaneBlockProposalV1) {
    let (keys, validator_set) = two_validator_set();
    let proposal = lane_block_proposal(&validator_set);
    (keys, validator_set, proposal)
}

fn two_validator_qc(
    proposal: &LaneBlockProposalV1,
    validator_set: &[PeerId],
    keys: &[KeyPair; 2],
    phase: CertPhase,
) -> LaneBlockQcV1 {
    let body = proposal.vote_body(phase);
    let votes = [signed_vote(&body, &keys[0]), signed_vote(&body, &keys[1])];
    aggregate_lane_block_votes_to_qc(body, validator_set.to_vec(), &votes)
        .expect("two-validator lane block QC")
}

fn three_validator_set() -> ([KeyPair; 3], Vec<PeerId>) {
    let keys = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let mut validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    (keys, validator_set)
}

fn three_validator_proposal() -> ([KeyPair; 3], Vec<PeerId>, LaneBlockProposalV1) {
    let (keys, validator_set) = three_validator_set();
    let proposal = lane_block_proposal(&validator_set);
    (keys, validator_set, proposal)
}

fn three_validator_qc(
    proposal: &LaneBlockProposalV1,
    validator_set: &[PeerId],
    keys: &[KeyPair; 3],
    phase: CertPhase,
) -> LaneBlockQcV1 {
    let body = proposal.vote_body(phase);
    let votes = [
        signed_vote(&body, &keys[0]),
        signed_vote(&body, &keys[1]),
        signed_vote(&body, &keys[2]),
    ];
    aggregate_lane_block_votes_to_qc(body, validator_set.to_vec(), &votes)
        .expect("three-validator lane block QC")
}

fn same_lane_slot(
    proposal: &LaneBlockProposalV1,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_incarnation: Hash,
    lane_block_height: u64,
) -> bool {
    lane_id == proposal.descriptor.lane_id
        && dataspace_id == proposal.descriptor.dataspace_id
        && lane_incarnation == proposal.descriptor.lane_incarnation
        && lane_block_height == proposal.descriptor.lane_block_height
}

fn any_lane_slot(
    proposals: &[&LaneBlockProposalV1],
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_incarnation: Hash,
    lane_block_height: u64,
) -> bool {
    proposals.iter().any(|proposal| {
        same_lane_slot(
            proposal,
            lane_id,
            dataspace_id,
            lane_incarnation,
            lane_block_height,
        )
    })
}

fn autonomous_payload_fixture(keypairs: &[KeyPair]) -> (Hash, u64, LaneExecutablePayloadV1) {
    let mut validator_set = keypairs.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let entrypoint = TransactionEntrypoint::Time(TimeTriggerEntrypoint {
        id: "lane-autonomous-checkpoint"
            .parse()
            .expect("fixture trigger id"),
        instructions: ExecutionStep(ConstVec::from(Vec::<InstructionBox>::new())),
        authority: AccountId::new(keypairs[0].public_key().clone()),
    });
    let entrypoint_hash = Hash::from(entrypoint.hash());
    let mut descriptor = LaneBlockDescriptorV1 {
        lane_id: LaneId::new(7),
        dataspace_id: DataSpaceId::new(11),
        lane_incarnation: Hash::new(b"lane-autonomous-checkpoint-incarnation"),
        proposal_height: 13,
        previous_lane_block_height: 12,
        previous_lane_block_descriptor_hash: Some(Hash::new(b"lane-autonomous-predecessor")),
        lane_block_height: 13,
        lane_block_view: 0,
        subject_hash: Hash::new(b"lane-autonomous-subject"),
        payload_ownership_hash: Hash::new(b"lane-autonomous-ownership"),
        rbc_instance_hash: Hash::new(b"lane-autonomous-rbc"),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: vec![entrypoint_hash],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set: validator_set.clone(),
        validator_count: u32::try_from(validator_set.len()).expect("validator count"),
        min_quorum: u32::try_from(crate::sumeragi::network_topology::commit_quorum_from_len(
            validator_set.len(),
        ))
        .expect("fixture quorum"),
        qc_mode_tag: "permissioned:lane:7:dataspace:11".to_owned(),
        descriptor_hash: Hash::prehashed([0; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: Some(LaneBlockProposalPayloadHintV1 {
            proposal_height: 13,
            proposal_view: 3,
            proposal_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                b"lane-autonomous-anchor",
            )),
        }),
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    let chain_id_hash = Hash::new(b"lane-autonomous-chain");
    let epoch = 4;
    let producer = deterministic_lane_author(&validator_set, proposal.descriptor.lane_block_height)
        .cloned()
        .expect("fixture has a deterministic lane author");
    let producer_key = keypairs
        .iter()
        .find(|keypair| keypair.public_key() == producer.public_key())
        .expect("producer fixture key");
    let accepted =
        AcceptedTransaction::new_unchecked_entrypoint(std::borrow::Cow::Owned(entrypoint.clone()));
    let routing_plan = RoutingPlan::single(crate::queue::RoutingDecision::new(
        proposal.descriptor.lane_id,
        proposal.descriptor.dataspace_id,
    ));
    let reservation = LaneQueueReservationKeyV2 {
        version: LaneQueueReservationKeyV2::VERSION,
        signed_transaction_hash: accepted.hash(),
        entrypoint_hash: entrypoint.hash(),
        queue_plan_admission_binding_hash: Hash::new(
            b"lane-consensus-queue-plan-admission-binding",
        ),
        routing_plan_digest: routing_plan.digest(),
        coordinator_leg: routing_plan.coordinator_leg(),
        lane_id: proposal.descriptor.lane_id,
        dataspace_id: proposal.descriptor.dataspace_id,
        lane_incarnation: proposal.descriptor.lane_incarnation,
        proposal_height: proposal.descriptor.proposal_height,
        lane_block_height: proposal.descriptor.lane_block_height,
        lane_block_view: proposal.descriptor.lane_block_view,
        reservation_owner_hash: Hash::new(b"lane-autonomous-reservation-owner"),
        proposal_identity_hash: proposal.proposal_hash,
    };
    let payload = LaneExecutablePayloadV1::new_signed_with_reservations(
        chain_id_hash,
        epoch,
        proposal,
        vec![entrypoint],
        vec![reservation],
        vec![routing_plan],
        vec![None],
        producer,
        producer_key.private_key(),
    )
    .expect("signed autonomous payload");
    (chain_id_hash, epoch, payload)
}

#[test]
fn autonomous_payload_v2_is_hint_neutral_and_rejects_other_versions() {
    let keypairs = [
        checked_bls_keypair(71),
        checked_bls_keypair(72),
        checked_bls_keypair(73),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    assert_eq!(payload.version, LANE_EXECUTABLE_PAYLOAD_VERSION_V2);

    let mut hint_free = payload.clone();
    hint_free.origin_proposal.payload_block_hint = None;
    hint_free
        .validate(chain_id_hash, epoch)
        .expect("removing the advisory hint preserves authentication");
    let payload_hash = hint_free.payload_hash;
    let producer_signature = hint_free.producer_signature.clone();
    let reservation_bytes = hint_free.reservation_keys.encode();
    let replacement_hint = LaneBlockProposalPayloadHintV1 {
        proposal_height: hint_free.origin_proposal.descriptor.proposal_height,
        proposal_view: 9,
        proposal_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            b"finalized-autonomous-global-anchor",
        )),
    };
    let attached = hint_free
        .attach_global_hint_exact(replacement_hint, chain_id_hash, epoch)
        .expect("the finalized hint does not change authenticated payload identity");
    assert_eq!(
        attached.origin_proposal.payload_block_hint,
        Some(replacement_hint)
    );
    assert_eq!(attached.payload_hash, payload_hash);
    assert_eq!(attached.producer_signature, producer_signature);
    assert_eq!(attached.reservation_keys.encode(), reservation_bytes);
    assert_eq!(
        payload.attach_global_hint_exact(replacement_hint, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::InvalidGlobalAnchorHint),
        "an already hinted payload cannot be rebound to another carrier"
    );
    let mut zero_height = replacement_hint;
    zero_height.proposal_height = 0;
    assert_eq!(
        hint_free.attach_global_hint_exact(zero_height, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::InvalidGlobalAnchorHint)
    );
    let mut zero_hash = replacement_hint;
    zero_hash.proposal_block_hash =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0; Hash::LENGTH]));
    assert_eq!(
        hint_free.attach_global_hint_exact(zero_hash, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::InvalidGlobalAnchorHint)
    );

    let mut legacy = payload.clone();
    legacy.version = 1;
    assert_eq!(
        legacy.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::UnsupportedVersion)
    );
    let mut unknown = payload;
    unknown.version = LANE_EXECUTABLE_PAYLOAD_VERSION_V2 + 1;
    assert_eq!(
        unknown.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::UnsupportedVersion)
    );
}

#[test]
fn autonomous_payload_requires_height_rotated_committee_author() {
    let keypairs = [
        checked_bls_keypair(74),
        checked_bls_keypair(75),
        checked_bls_keypair(76),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    let descriptor = &payload.origin_proposal.descriptor;
    assert_eq!(
        deterministic_lane_author(&descriptor.validator_set, descriptor.lane_block_height),
        Some(&payload.producer),
        "the positive fixture must rotate to the exact lane-height author",
    );

    let wrong_key = keypairs
        .iter()
        .find(|keypair| keypair.public_key() != payload.producer.public_key())
        .expect("fixture contains another committee signer");
    let mut wrong_author = payload.clone();
    wrong_author.producer = peer(wrong_key);
    wrong_author.producer_signature = Signature::try_new(
        wrong_key.private_key(),
        &wrong_author.producer_signature_preimage(),
    )
    .expect("wrong lane author can still make a cryptographically valid signature")
    .payload()
    .to_vec();
    assert_eq!(
        wrong_author.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::ProducerNotDeterministicAuthor),
        "committee membership and a valid signature must not confer slot authorship",
    );

    let mut hint_free = payload.clone();
    hint_free.origin_proposal.payload_block_hint = None;
    let attached = hint_free
        .attach_global_hint_exact(
            LaneBlockProposalPayloadHintV1 {
                proposal_height: descriptor.proposal_height,
                proposal_view: 91,
                proposal_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                    b"lane-author-independent-global-view",
                )),
            },
            chain_id_hash,
            epoch,
        )
        .expect("global carrier view must not change autonomous authorship");
    assert_eq!(attached.producer, payload.producer);
    assert_eq!(attached.producer_signature, payload.producer_signature);
}

#[test]
fn autonomous_payload_envelope_is_exact_bounded_and_fail_closed() {
    let keypairs = [
        checked_bls_keypair(81),
        checked_bls_keypair(82),
        checked_bls_keypair(83),
    ];
    let (chain_id_hash, epoch, mut payload) = autonomous_payload_fixture(&keypairs);
    payload.origin_proposal.payload_block_hint = None;
    payload
        .validate(chain_id_hash, epoch)
        .expect("V2 payload remains authenticated after removing its advisory hint");
    let reservation_bytes = payload.reservation_keys.encode();
    let envelope = autonomous_lane_payload_envelope(&payload, chain_id_hash, epoch)
        .expect("hint-free payload encodes into a bounded global anchor");
    let decoded = decode_autonomous_lane_payload_envelope(&envelope, chain_id_hash, epoch)
        .expect("canonical autonomous anchor decodes");
    assert_eq!(decoded, payload);
    assert_eq!(decoded.reservation_keys.encode(), reservation_bytes);
    let payload_hash = payload
        .computed_payload_hash()
        .expect("compute canonical payload identity");
    let producer_preimage = payload.producer_signature_preimage();
    {
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        assert_eq!(
            autonomous_lane_payload_envelope(&payload, chain_id_hash, epoch)
                .expect("encode envelope under alternate ambient layout"),
            envelope,
            "autonomous envelope bytes must ignore the caller's ambient Norito layout"
        );
        assert_eq!(
            decode_autonomous_lane_payload_envelope(&envelope, chain_id_hash, epoch)
                .expect("decode canonical envelope under alternate ambient layout"),
            payload
        );
        assert_eq!(
            payload
                .computed_payload_hash()
                .expect("compute payload identity under alternate ambient layout"),
            payload_hash
        );
        assert_eq!(
            payload.producer_signature_preimage(),
            producer_preimage,
            "producer signature identity must ignore the caller's ambient Norito layout"
        );
    }

    let producer_key = keypairs
        .iter()
        .find(|keypair| keypair.public_key() == payload.producer.public_key())
        .expect("payload producer fixture key");
    let nonzero_view_proposal =
        retarget_lane_block_proposal_exact_view(&payload.origin_proposal, 1)
            .expect("construct a canonical nonzero-view payload control");
    let mut nonzero_view_reservations = payload.reservation_keys.clone();
    for reservation in &mut nonzero_view_reservations {
        reservation.lane_block_view = 1;
        reservation.proposal_identity_hash = nonzero_view_proposal.proposal_hash;
    }
    let nonzero_view_payload = LaneExecutablePayloadV1::new_signed_with_reservations(
        chain_id_hash,
        epoch,
        nonzero_view_proposal,
        payload.entrypoints.clone(),
        nonzero_view_reservations,
        payload.routing_plans.clone(),
        payload.native_amx_receipts.clone(),
        payload.producer.clone(),
        producer_key.private_key(),
    )
    .expect("construct independently valid nonzero-view payload");
    assert_eq!(
        autonomous_lane_payload_envelope(&nonzero_view_payload, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::InvalidGlobalAnchorHint)
    );
    let nonzero_view_descriptor = &nonzero_view_payload.origin_proposal.descriptor;
    let mut nonzero_view_envelope = envelope.clone();
    nonzero_view_envelope.lane_block_view = nonzero_view_descriptor.lane_block_view;
    nonzero_view_envelope.proposal_hash = nonzero_view_payload.origin_proposal.proposal_hash;
    nonzero_view_envelope.descriptor_hash = nonzero_view_descriptor.descriptor_hash;
    nonzero_view_envelope.payload_hash = nonzero_view_payload.payload_hash;
    nonzero_view_envelope.producer = nonzero_view_payload.producer.clone();
    nonzero_view_envelope.canonical_payload =
        norito::to_bytes(&nonzero_view_payload).expect("nonzero-view payload encodes");
    assert_eq!(
        decode_autonomous_lane_payload_envelope(&nonzero_view_envelope, chain_id_hash, epoch,),
        Err(LaneAutonomousArtifactError::InvalidGlobalAnchorHint)
    );

    let mut legacy_envelope = envelope.clone();
    legacy_envelope.version = 0;
    assert_eq!(
        decode_autonomous_lane_payload_envelope(&legacy_envelope, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::UnsupportedVersion)
    );

    let mut field_substitution = envelope.clone();
    field_substitution.descriptor_hash = Hash::new(b"substituted-envelope-descriptor");
    assert_eq!(
        decode_autonomous_lane_payload_envelope(&field_substitution, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::PayloadEnvelopeMismatch)
    );

    let mut substituted_reservations = payload.reservation_keys.clone();
    substituted_reservations[0].reservation_owner_hash =
        Hash::new(b"substituted-reservation-owner");
    let substituted_payload = LaneExecutablePayloadV1::new_signed_with_reservations(
        chain_id_hash,
        epoch,
        payload.origin_proposal.clone(),
        payload.entrypoints.clone(),
        substituted_reservations,
        payload.routing_plans.clone(),
        payload.native_amx_receipts.clone(),
        payload.producer.clone(),
        producer_key.private_key(),
    )
    .expect("construct a second independently valid payload body");
    let mut body_substitution = envelope.clone();
    body_substitution.canonical_payload =
        norito::to_bytes(&substituted_payload).expect("substituted payload encodes");
    assert_eq!(
        decode_autonomous_lane_payload_envelope(&body_substitution, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::PayloadEnvelopeMismatch)
    );

    let mut trailing = envelope.clone();
    trailing.canonical_payload.push(0);
    assert_eq!(
        decode_autonomous_lane_payload_envelope(&trailing, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::InvalidCanonicalPayloadEncoding)
    );

    let mut noncanonical = envelope.clone();
    noncanonical.canonical_payload =
        norito::to_compressed_bytes(&payload, Some(norito::CompressionConfig::default()))
            .expect("alternate valid payload framing encodes");
    assert_ne!(noncanonical.canonical_payload, envelope.canonical_payload);
    assert_eq!(
        decode_autonomous_lane_payload_envelope(&noncanonical, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::InvalidCanonicalPayloadEncoding)
    );

    let mut oversized = envelope;
    oversized.canonical_payload = vec![0; MAX_MERGE_EXECUTION_AUTONOMOUS_SOURCE_BYTES + 1];
    assert_eq!(
        decode_autonomous_lane_payload_envelope(&oversized, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::PayloadEnvelopeByteLimitExceeded)
    );
}

fn durable_new_view_certificate(
    source: &LaneBlockProposalV1,
    payload: &LaneExecutablePayloadV1,
    keypairs: &[KeyPair],
    chain_id_hash: Hash,
    epoch: u64,
) -> DurableLaneBlockNewViewCertificateV1 {
    let target_view = source
        .descriptor
        .lane_block_view
        .checked_add(1)
        .expect("fixture view");
    let body =
        LaneBlockNewViewBodyV1::for_transition(source, payload, target_view, chain_id_hash, epoch)
            .expect("NewView body");
    let votes = keypairs
        .iter()
        .map(|keypair| {
            LaneBlockNewViewVoteV1::new_signed(body.clone(), peer(keypair), keypair.private_key())
                .expect("NewView vote")
        })
        .collect::<Vec<_>>();
    let certificate = aggregate_lane_block_new_view_votes(
        body,
        payload.origin_proposal.descriptor.validator_set.clone(),
        &votes,
    )
    .expect("NewView certificate");
    DurableLaneBlockNewViewCertificateV1 {
        certificate,
        signer_pops: signer_pops(keypairs),
    }
}

#[test]
fn payload_availability_deliver_binds_exact_durable_payload() {
    let keypairs = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    let body = payload.origin_proposal.vote_body(CertPhase::Prepare);
    let votes = signed_autonomous_prepare_votes(
        &payload,
        &payload.origin_proposal,
        chain_id_hash,
        epoch,
        &keypairs,
    );
    let certificate = aggregate_lane_block_votes_to_qc(
        body,
        payload.origin_proposal.descriptor.validator_set.clone(),
        &votes,
    )
    .expect("availability READY quorum");
    let durable = DurableLanePayloadAvailabilityCertificateV1 { certificate };
    validate_lane_payload_availability_certificate(&durable, &payload, chain_id_hash, epoch)
        .expect("availability DELIVER certificate");

    let mut wrong_payload = durable.clone();
    wrong_payload
        .certificate
        .payload_availability_qc
        .as_mut()
        .expect("availability QC")
        .body
        .executable_payload_hash = Hash::new(b"wrong-availability-payload");
    assert_eq!(
        validate_lane_payload_availability_certificate(
            &wrong_payload,
            &payload,
            chain_id_hash,
            epoch,
        ),
        Err(LaneAutonomousArtifactError::AvailabilityMismatch)
    );
    let mut forged = durable.clone();
    forged
        .certificate
        .payload_availability_qc
        .as_mut()
        .expect("availability QC")
        .bls_aggregate_signature[0] ^= 1;
    assert_eq!(
        validate_lane_payload_availability_certificate(&forged, &payload, chain_id_hash, epoch,),
        Err(LaneAutonomousArtifactError::InvalidAvailabilityCertificate)
    );
    let mut forged_prepare = durable;
    forged_prepare.certificate.bls_aggregate_signature[0] ^= 1;
    assert_eq!(
        validate_lane_payload_availability_certificate(
            &forged_prepare,
            &payload,
            chain_id_hash,
            epoch,
        ),
        Err(LaneAutonomousArtifactError::InvalidAvailabilityCertificate)
    );
}

#[test]
fn payload_availability_qc_rejects_duplicate_bitmap_roster_and_pop_attacks() {
    let keypairs = [
        checked_bls_keypair(31),
        checked_bls_keypair(32),
        checked_bls_keypair(33),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    let outer_votes = signed_autonomous_prepare_votes(
        &payload,
        &payload.origin_proposal,
        chain_id_hash,
        epoch,
        &keypairs,
    );
    let ready_votes = outer_votes
        .iter()
        .map(|vote| {
            vote.payload_availability_vote
                .clone()
                .expect("fixture READY vote")
        })
        .collect::<Vec<_>>();
    let availability_body = ready_votes[0].body.clone();
    let validator_set = payload.origin_proposal.descriptor.validator_set.clone();
    assert!(
        norito::to_bytes(&availability_body)
            .expect("availability body encodes")
            .len()
            <= MAX_LANE_PAYLOAD_AVAILABILITY_BODY_BYTES
    );

    let mut oversized_body = availability_body.clone();
    oversized_body.validator_count =
        u32::try_from(MAX_LANE_BLOCK_VALIDATORS + 1).expect("hard cap fits u32");
    assert_eq!(
        validate_lane_payload_availability_body_shape(&oversized_body),
        Err(LaneAutonomousArtifactError::InvalidAvailabilityBody)
    );
    let mut oversized_domain = availability_body.clone();
    oversized_domain.qc_mode_tag = "x".repeat(MAX_LANE_PAYLOAD_AVAILABILITY_BODY_BYTES + 1);
    assert_eq!(
        validate_lane_payload_availability_body_shape(&oversized_domain),
        Err(LaneAutonomousArtifactError::InvalidAvailabilityBody)
    );
    let mut lane_height_above_proposal = availability_body.clone();
    lane_height_above_proposal.proposal_height = lane_height_above_proposal
        .lane_block_height
        .saturating_sub(1);
    validate_lane_payload_availability_body_shape(&lane_height_above_proposal)
        .expect("availability coordinates use independent global and lane-local heights");

    assert_eq!(
        aggregate_lane_payload_availability_votes(
            availability_body.clone(),
            validator_set.clone(),
            &[ready_votes[0].clone(), ready_votes[0].clone()],
        ),
        Err(LaneAutonomousArtifactError::DuplicateAvailabilitySigner)
    );

    let qc =
        aggregate_lane_payload_availability_votes(availability_body, validator_set, &ready_votes)
            .expect("valid READY QC");
    assert!(
        norito::to_bytes(&qc)
            .expect("availability QC encodes")
            .len()
            <= MAX_LANE_PAYLOAD_AVAILABILITY_QC_BYTES
    );

    let mut trailing_bit = qc.clone();
    *trailing_bit
        .signers_bitmap
        .last_mut()
        .expect("fixture signer bitmap") |= 0b1000_0000;
    assert_eq!(
        validate_lane_payload_availability_qc(&trailing_bit),
        Err(LaneAutonomousArtifactError::InvalidAvailabilityBitmap)
    );

    let mut below_quorum = qc.clone();
    below_quorum.signers_bitmap = vec![0b0000_0001];
    assert_eq!(
        validate_lane_payload_availability_qc(&below_quorum),
        Err(LaneAutonomousArtifactError::AvailabilityQuorumNotMet)
    );

    let mut duplicate_roster = qc.clone();
    duplicate_roster.validator_set[1] = duplicate_roster.validator_set[0].clone();
    assert_eq!(
        validate_lane_payload_availability_qc(&duplicate_roster),
        Err(LaneAutonomousArtifactError::InvalidAvailabilityBody)
    );

    let mut invalid_pop = qc;
    invalid_pop.validator_set_pops[0][0] ^= 1;
    assert_eq!(
        validate_lane_payload_availability_qc(&invalid_pop),
        Err(LaneAutonomousArtifactError::InvalidAvailabilityPop)
    );
}

#[test]
fn payload_availability_rejects_authenticated_new_view_recertification() {
    let keypairs = [
        checked_bls_keypair(41),
        checked_bls_keypair(42),
        checked_bls_keypair(43),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    let source = payload.origin_proposal.clone();
    let target = retarget_lane_block_proposal_view(&source, 1).expect("next-view proposal");
    let new_view = durable_new_view_certificate(&source, &payload, &keypairs, chain_id_hash, epoch);
    let mut lane_height_above_proposal = new_view.certificate.body.clone();
    lane_height_above_proposal.proposal_height = lane_height_above_proposal
        .lane_block_height
        .saturating_sub(1);
    validate_lane_block_new_view_body(&lane_height_above_proposal)
        .expect("NewView coordinates use independent global and lane-local heights");
    let mut oversized_mode_tag = new_view.certificate.body.clone();
    oversized_mode_tag.qc_mode_tag =
        "x".repeat(MAX_LANE_NEW_VIEW_QC_MODE_TAG_BYTES.saturating_add(1));
    assert_eq!(
        validate_lane_block_new_view_body(&oversized_mode_tag),
        Err(LaneAutonomousArtifactError::InvalidNewViewBody)
    );
    validate_lane_block_new_view_transition(
        &source,
        &target,
        &payload,
        &new_view,
        chain_id_hash,
        epoch,
    )
    .expect("authenticated contiguous NewView transition");

    let votes = signed_autonomous_prepare_votes(&payload, &target, chain_id_hash, epoch, &keypairs);
    let certificate = aggregate_lane_block_votes_to_qc(
        target.vote_body(CertPhase::Prepare),
        target.descriptor.validator_set.clone(),
        &votes,
    )
    .expect("next-view exact availability QC");
    let durable = DurableLanePayloadAvailabilityCertificateV1 { certificate };
    assert_eq!(
        validate_lane_payload_availability_certificate(&durable, &payload, chain_id_hash, epoch,),
        Err(LaneAutonomousArtifactError::AvailabilityMismatch),
        "NewView is only a transport cursor and must not create a second READY subject",
    );

    let mut stale_origin = durable.clone();
    stale_origin
        .certificate
        .payload_availability_qc
        .as_mut()
        .expect("availability QC")
        .body
        .origin_proposal_hash = Hash::new(b"stale-origin-rebinding");
    assert_eq!(
        validate_lane_payload_availability_certificate(
            &stale_origin,
            &payload,
            chain_id_hash,
            epoch,
        ),
        Err(LaneAutonomousArtifactError::AvailabilityMismatch)
    );

    let mut stale_incarnation = durable.clone();
    stale_incarnation
        .certificate
        .payload_availability_qc
        .as_mut()
        .expect("availability QC")
        .body
        .lane_incarnation = Hash::new(b"recreated-lane-incarnation");
    assert_eq!(
        validate_lane_payload_availability_certificate(
            &stale_incarnation,
            &payload,
            chain_id_hash,
            epoch,
        ),
        Err(LaneAutonomousArtifactError::AvailabilityMismatch)
    );

    let unrelated = {
        let mut proposal = target.clone();
        proposal.descriptor.accepted_transaction_hashes[0] =
            Hash::new(b"unrelated-proposal-entrypoint");
        proposal.descriptor.descriptor_hash = proposal.descriptor.computed_descriptor_hash();
        proposal.proposal_hash = proposal.computed_proposal_hash();
        proposal
    };
    assert_eq!(
        lane_payload_availability_body(&payload, &unrelated, chain_id_hash, epoch,),
        Err(LaneAutonomousArtifactError::AvailabilityMismatch)
    );

    let skipped = retarget_lane_block_proposal_exact_view(&source, 2)
        .expect("canonical but unauthorized skipped-view proposal");
    assert_eq!(
        validate_lane_block_new_view_transition(
            &source,
            &skipped,
            &payload,
            &new_view,
            chain_id_hash,
            epoch,
        ),
        Err(LaneAutonomousArtifactError::InvalidNewViewBody)
    );
}

#[test]
fn autonomous_session_requires_authorized_ready_quorum_and_resists_cache_flood() {
    let keypairs = [
        checked_bls_keypair(51),
        checked_bls_keypair(52),
        checked_bls_keypair(53),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    let proposal = payload.origin_proposal.clone();
    let availability_body =
        lane_payload_availability_body(&payload, &proposal, chain_id_hash, epoch)
            .expect("authorized availability body");
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let mut cache = LaneBlockSessionCache::new(1);
    cache
        .insert_proposal(proposal.clone())
        .expect("cache autonomous proposal");
    cache
        .authorize_payload_availability(&proposal, availability_body.clone())
        .expect("authorize exact durable payload");

    let unsigned_prepare = signed_vote(&proposal.vote_body(CertPhase::Prepare), &keypairs[0]);
    assert_eq!(
        cache.insert_vote(unsigned_prepare, None),
        Err(LaneBlockSessionError::AvailabilityMismatch)
    );

    for nonce in 0_u8..32 {
        let proposal_hash = Hash::new([b"unauthorized-ready-flood-".as_slice(), &[nonce]].concat());
        let descriptor_hash =
            Hash::new([b"unauthorized-ready-descriptor-".as_slice(), &[nonce]].concat());
        let mut body = proposal.vote_body(CertPhase::Prepare);
        body.proposal_hash = proposal_hash;
        body.descriptor_hash = descriptor_hash;
        let mut ready_body = availability_body.clone();
        ready_body.current_proposal_hash = proposal_hash;
        ready_body.current_descriptor_hash = descriptor_hash;
        let vote = LaneBlockVoteV1 {
            body,
            payload_availability_vote: Some(LanePayloadAvailabilityVoteV1 {
                body: ready_body,
                signer: peer(&keypairs[0]),
                validator_set_pops: aligned_validator_pops(
                    &proposal.descriptor.validator_set,
                    &keypairs,
                ),
                // Shape-valid but deliberately unverified: authorization
                // rejection must happen before any cryptographic work.
                bls_signature: vec![0; LANE_BLS_PROOF_BYTES],
            }),
            signer: peer(&keypairs[0]),
            bls_signature: vec![0; LANE_BLS_PROOF_BYTES],
        };
        assert_eq!(
            cache.insert_vote(vote, None),
            Err(LaneBlockSessionError::AvailabilityNotAuthorized)
        );
    }
    assert_eq!(cache.len(), 1);
    assert_eq!(
        cache
            .get(&key)
            .and_then(|session| session.payload_availability_body.as_ref()),
        Some(&availability_body)
    );

    for keypair in &keypairs {
        cache
            .insert_vote(
                signed_autonomous_prepare_vote(
                    &payload,
                    &proposal,
                    chain_id_hash,
                    epoch,
                    keypair,
                    &keypairs,
                ),
                None,
            )
            .expect("cache exact READY vote");
    }
    let prepare_qc = cache
        .get(&key)
        .and_then(|session| session.prepare_qc.as_ref())
        .expect("READY quorum seals prepare QC");
    assert!(prepare_qc.payload_availability_qc.is_some());
}

#[test]
fn autonomous_payload_body_cap_reserves_consensus_envelope_headroom() {
    assert_eq!(
        MAX_LANE_EXECUTABLE_PAYLOAD_BYTES * 2,
        MAX_MERGE_EXECUTION_SOURCE_BUNDLE_BYTES,
        "an executable payload must leave half of its source bundle for authenticated proof material"
    );
    assert_eq!(
        MAX_LANE_EXECUTABLE_PAYLOAD_BYTES + LANE_EXECUTABLE_ENVELOPE_HEADROOM_BYTES,
        iroha_config::parameters::defaults::network::MAX_FRAME_BYTES_CONSENSUS.get(),
    );
    assert!(lane_executable_payload_body_within_limit(
        MAX_LANE_EXECUTABLE_PAYLOAD_BYTES - 1
    ));
    assert!(lane_executable_payload_body_within_limit(
        MAX_LANE_EXECUTABLE_PAYLOAD_BYTES
    ));
    assert!(!lane_executable_payload_body_within_limit(
        MAX_LANE_EXECUTABLE_PAYLOAD_BYTES + 1
    ));
}

#[test]
fn native_amx_receipt_vector_is_payload_hash_bound_and_exactly_aligned() {
    let keypairs = [
        checked_bls_keypair(21),
        checked_bls_keypair(22),
        checked_bls_keypair(23),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    let descriptor = &payload.origin_proposal.descriptor;
    let receipt = NativeAmxReceipt {
        version: 2,
        source_id: [0xA5; Hash::LENGTH],
        chain_id_hash,
        plan_digest: Hash::new(b"payload-hash-bound-native-amx-plan"),
        lane_id: descriptor.lane_id,
        dataspace_id: descriptor.dataspace_id,
        lane_incarnation: descriptor.lane_incarnation,
        authority_context_height: descriptor.proposal_height,
        lane_block_height: descriptor.lane_block_height,
        lane_block_view: descriptor.lane_block_view,
        coordinator_proposal_hash: payload.origin_proposal.proposal_hash,
        legs: Vec::new(),
    };
    let with_receipt = compute_lane_executable_payload_hash(
        payload.version,
        chain_id_hash,
        epoch,
        &payload.origin_proposal,
        &payload.entrypoints,
        &payload.reservation_keys,
        &payload.routing_plans,
        &[Some(receipt)],
    )
    .expect("receipt-bearing payload hash");
    assert_ne!(payload.payload_hash, with_receipt);

    let mut misaligned = payload;
    misaligned.native_amx_receipts.push(None);
    assert_eq!(
        misaligned.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::NativeAmxReceiptMismatch)
    );
}

#[test]
fn autonomous_payload_rejects_missing_extra_and_cross_bound_exact_slots() {
    let keypairs = [
        checked_bls_keypair(61),
        checked_bls_keypair(62),
        checked_bls_keypair(63),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);

    let mut missing_reservation = payload.clone();
    missing_reservation.reservation_keys.clear();
    assert_eq!(
        missing_reservation.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::ReservationMismatch)
    );
    let mut extra_reservation = payload.clone();
    extra_reservation
        .reservation_keys
        .push(payload.reservation_keys[0]);
    assert_eq!(
        extra_reservation.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::ReservationMismatch)
    );
    let mut zero_owner = payload.clone();
    zero_owner.reservation_keys[0].reservation_owner_hash = Hash::prehashed([0; Hash::LENGTH]);
    assert_eq!(
        zero_owner.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::ReservationMismatch)
    );
    let mut zero_proposal_identity = payload.clone();
    zero_proposal_identity.reservation_keys[0].proposal_identity_hash =
        Hash::prehashed([0; Hash::LENGTH]);
    assert_eq!(
        zero_proposal_identity.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::ReservationMismatch)
    );
    let mut unsupported_reservation_version = payload.clone();
    unsupported_reservation_version.reservation_keys[0].version =
        LaneQueueReservationKeyV2::VERSION + 1;
    assert_eq!(
        unsupported_reservation_version.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::ReservationMismatch)
    );

    let mut missing_plan = payload.clone();
    missing_plan.routing_plans.clear();
    assert_eq!(
        missing_plan.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::RoutingPlanMismatch)
    );
    let mut extra_plan = payload.clone();
    extra_plan
        .routing_plans
        .push(payload.routing_plans[0].clone());
    assert_eq!(
        extra_plan.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::RoutingPlanMismatch)
    );
    let mut cross_bound_plan = payload.clone();
    cross_bound_plan.routing_plans[0] = RoutingPlan::single(crate::queue::RoutingDecision::new(
        LaneId::new(99),
        DataSpaceId::new(101),
    ));
    assert_eq!(
        cross_bound_plan.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::RoutingPlanMismatch)
    );

    let mut missing_receipt_slot = payload.clone();
    missing_receipt_slot.native_amx_receipts.clear();
    assert_eq!(
        missing_receipt_slot.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::NativeAmxReceiptMismatch)
    );
    let mut extra_receipt_slot = payload.clone();
    extra_receipt_slot.native_amx_receipts.push(None);
    assert_eq!(
        extra_receipt_slot.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::NativeAmxReceiptMismatch)
    );

    let descriptor = payload.origin_proposal.descriptor.clone();
    let mut forged_receipt = payload;
    forged_receipt.native_amx_receipts[0] = Some(NativeAmxReceipt {
        version: 2,
        source_id: [0x7A; Hash::LENGTH],
        chain_id_hash,
        plan_digest: forged_receipt.routing_plans[0].digest(),
        lane_id: descriptor.lane_id,
        dataspace_id: descriptor.dataspace_id,
        lane_incarnation: descriptor.lane_incarnation,
        authority_context_height: descriptor.proposal_height,
        lane_block_height: descriptor.lane_block_height,
        lane_block_view: descriptor.lane_block_view,
        coordinator_proposal_hash: forged_receipt.origin_proposal.proposal_hash,
        legs: Vec::new(),
    });
    assert_eq!(
        forged_receipt.validate(chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::NativeAmxReceiptMismatch)
    );
}

#[test]
fn compacted_new_view_checkpoint_is_independently_restart_verifiable() {
    let keypairs = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    let source = retarget_lane_block_proposal_exact_view(&payload.origin_proposal, 256)
        .expect("canonical checkpoint source");
    let target =
        retarget_lane_block_proposal_view(&source, 257).expect("canonical checkpoint target");
    let checkpoint = DurableLaneBlockViewCheckpointV1 {
        source_proposal: source.clone(),
        target_proposal: target,
        certificate: durable_new_view_certificate(
            &source,
            &payload,
            &keypairs,
            chain_id_hash,
            epoch,
        ),
    };

    validate_lane_block_view_checkpoint(&checkpoint, &payload, chain_id_hash, epoch)
        .expect("checkpoint validates without the first 256 certificates");
    assert_eq!(checkpoint.source_proposal.descriptor.lane_block_view, 256);
    assert_eq!(checkpoint.target_proposal.descriptor.lane_block_view, 257);
}

#[test]
fn compacted_new_view_checkpoint_rejects_forged_jump_and_replay_domains() {
    let keypairs = [
        checked_bls_keypair(11),
        checked_bls_keypair(12),
        checked_bls_keypair(13),
    ];
    let (chain_id_hash, epoch, payload) = autonomous_payload_fixture(&keypairs);
    let source = retarget_lane_block_proposal_exact_view(&payload.origin_proposal, 256)
        .expect("canonical checkpoint source");
    let target =
        retarget_lane_block_proposal_view(&source, 257).expect("canonical checkpoint target");
    let mut checkpoint = DurableLaneBlockViewCheckpointV1 {
        source_proposal: source.clone(),
        target_proposal: target,
        certificate: durable_new_view_certificate(
            &source,
            &payload,
            &keypairs,
            chain_id_hash,
            epoch,
        ),
    };

    checkpoint.source_proposal.descriptor.lane_block_view = 255;
    checkpoint.source_proposal.descriptor.descriptor_hash = checkpoint
        .source_proposal
        .descriptor
        .computed_descriptor_hash();
    checkpoint.source_proposal.proposal_hash = checkpoint.source_proposal.computed_proposal_hash();
    assert!(matches!(
        validate_lane_block_view_checkpoint(&checkpoint, &payload, chain_id_hash, epoch),
        Err(LaneAutonomousArtifactError::NewViewSourceMismatch)
    ));

    let valid_source = retarget_lane_block_proposal_exact_view(&payload.origin_proposal, 256)
        .expect("canonical checkpoint source");
    checkpoint.source_proposal = valid_source;
    assert!(matches!(
        validate_lane_block_view_checkpoint(
            &checkpoint,
            &payload,
            Hash::new(b"another-chain"),
            epoch,
        ),
        Err(LaneAutonomousArtifactError::ChainOrEpochMismatch)
    ));
    assert!(matches!(
        validate_lane_block_view_checkpoint(
            &checkpoint,
            &payload,
            chain_id_hash,
            epoch.saturating_add(1),
        ),
        Err(LaneAutonomousArtifactError::ChainOrEpochMismatch)
    ));
}

fn lane_block_fixture_entrypoint_hash(domain: &[u8], identity: &[u8], ordinal: u8) -> Hash {
    let mut preimage = b"lane-consensus-test-entrypoint:".to_vec();
    preimage.extend_from_slice(domain);
    preimage.push(0);
    preimage.extend_from_slice(identity);
    preimage.push(ordinal);
    Hash::new(preimage)
}

fn lane_block_proposal_at_height(
    validator_set: &[PeerId],
    lane_block_height: u64,
) -> LaneBlockProposalV1 {
    assert!(
        lane_block_height > 1,
        "fixture lane block height needs a predecessor"
    );
    let tag = u8::try_from(lane_block_height).unwrap_or(u8::MAX);
    let mut descriptor = LaneBlockDescriptorV1 {
        lane_id: LaneId::new(7),
        dataspace_id: DataSpaceId::new(11),
        lane_incarnation: Hash::new(b"lane-consensus-fixture-incarnation"),
        proposal_height: lane_block_height,
        previous_lane_block_height: lane_block_height - 1,
        previous_lane_block_descriptor_hash: Some(Hash::prehashed([tag - 1; Hash::LENGTH])),
        lane_block_height,
        lane_block_view: 2,
        subject_hash: Hash::prehashed([tag; Hash::LENGTH]),
        payload_ownership_hash: Hash::prehashed([tag.saturating_add(1); Hash::LENGTH]),
        rbc_instance_hash: Hash::prehashed([tag.saturating_add(2); Hash::LENGTH]),
        accepted_candidate_indices: vec![3, 1],
        accepted_transaction_hashes: vec![
            lane_block_fixture_entrypoint_hash(b"height", &lane_block_height.to_le_bytes(), 0),
            lane_block_fixture_entrypoint_hash(b"height", &lane_block_height.to_le_bytes(), 1),
        ],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set.to_vec()),
        validator_set: validator_set.to_vec(),
        validator_count: u32::try_from(validator_set.len()).expect("fixture validator count"),
        min_quorum: u32::try_from(crate::sumeragi::network_topology::commit_quorum_from_len(
            validator_set.len(),
        ))
        .expect("fixture quorum fits"),
        qc_mode_tag: "permissioned:lane:7:dataspace:11".to_string(),
        descriptor_hash: Hash::prehashed([0x00; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0x00; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn rebind_lane_block_proposal_route(
    mut proposal: LaneBlockProposalV1,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
) -> LaneBlockProposalV1 {
    proposal.descriptor.lane_id = lane_id;
    proposal.descriptor.dataspace_id = dataspace_id;
    proposal.descriptor.qc_mode_tag = format!(
        "permissioned:lane:{}:dataspace:{}",
        lane_id.as_u32(),
        dataspace_id.as_u64()
    );
    proposal.descriptor.descriptor_hash = proposal.descriptor.computed_descriptor_hash();
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn retag_lane_block_proposal_payload(
    mut proposal: LaneBlockProposalV1,
    tag: u8,
) -> LaneBlockProposalV1 {
    let mut entrypoint_identity = proposal.proposal_hash.as_ref().to_vec();
    entrypoint_identity.push(tag);
    proposal.descriptor.subject_hash = Hash::prehashed([tag; Hash::LENGTH]);
    proposal.descriptor.payload_ownership_hash =
        Hash::prehashed([tag.saturating_add(1); Hash::LENGTH]);
    proposal.descriptor.rbc_instance_hash = Hash::prehashed([tag.saturating_add(2); Hash::LENGTH]);
    proposal.descriptor.accepted_transaction_hashes = vec![
        lane_block_fixture_entrypoint_hash(b"retag", &entrypoint_identity, 0),
        lane_block_fixture_entrypoint_hash(b"retag", &entrypoint_identity, 1),
    ];
    proposal.descriptor.descriptor_hash = proposal.descriptor.computed_descriptor_hash();
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn conflicting_lane_block_proposal_next_view(
    proposal: LaneBlockProposalV1,
    tag: u8,
) -> LaneBlockProposalV1 {
    let mut proposal = retag_lane_block_proposal_payload(proposal, tag);
    proposal.descriptor.lane_block_view = proposal.descriptor.lane_block_view.saturating_add(1);
    proposal.descriptor.descriptor_hash = proposal.descriptor.computed_descriptor_hash();
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn lane_block_proposal_at_view(
    proposal: &LaneBlockProposalV1,
    lane_block_view: u64,
    tag: u8,
) -> LaneBlockProposalV1 {
    let mut proposal = retag_lane_block_proposal_payload(proposal.clone(), tag);
    proposal.descriptor.lane_block_view = lane_block_view;
    proposal.descriptor.descriptor_hash = proposal.descriptor.computed_descriptor_hash();
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

#[test]
fn lane_block_proposal_ingress_accepts_canonical_artifact() {
    let keypairs = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let mut validator_set = keypairs.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let proposal = lane_block_proposal(&validator_set);

    validate_lane_block_proposal(&proposal).expect("canonical proposal is valid");
    let body = proposal.vote_body(CertPhase::Prepare);
    assert_eq!(body.proposal_hash, proposal.proposal_hash);
    assert_eq!(body.descriptor_hash, proposal.descriptor.descriptor_hash);
    assert_eq!(body.validator_set_hash, HashOf::new(&validator_set));
    assert_eq!(
        body.accepted_transaction_hashes,
        proposal.descriptor.accepted_transaction_hashes
    );
}

#[test]
fn lane_block_proposal_ingress_accepts_coordinate_boundaries() {
    let keypairs = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let mut validator_set = keypairs.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();

    let mut first = lane_block_proposal(&validator_set);
    first.descriptor.proposal_height = 1;
    first.descriptor.previous_lane_block_height = 0;
    first.descriptor.previous_lane_block_descriptor_hash = None;
    first.descriptor.lane_block_height = 1;
    first.descriptor.descriptor_hash = first.descriptor.computed_descriptor_hash();
    first.proposal_hash = first.computed_proposal_hash();
    validate_lane_block_proposal(&first)
        .expect("the first lane block has a canonical zero-height predecessor");

    let mut highest = lane_block_proposal(&validator_set);
    highest.descriptor.proposal_height = 1;
    highest.descriptor.previous_lane_block_height = u64::MAX - 1;
    highest.descriptor.lane_block_height = u64::MAX;
    highest.descriptor.descriptor_hash = highest.descriptor.computed_descriptor_hash();
    highest.proposal_hash = highest.computed_proposal_hash();
    validate_lane_block_proposal(&highest)
        .expect("maximal contiguous lane coordinates are independent of proposal height");
}

#[test]
fn lane_block_proposal_ingress_rejects_adversarial_coordinates() {
    let keypairs = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let mut validator_set = keypairs.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let proposal = lane_block_proposal(&validator_set);

    let mut zero_proposal_height = proposal.clone();
    zero_proposal_height.descriptor.proposal_height = 0;
    zero_proposal_height.descriptor.descriptor_hash =
        zero_proposal_height.descriptor.computed_descriptor_hash();
    zero_proposal_height.proposal_hash = zero_proposal_height.computed_proposal_hash();
    assert_eq!(
        validate_lane_block_proposal(&zero_proposal_height),
        Err(LaneBlockProposalIngressError::InvalidBody)
    );

    let mut predecessor_gap = proposal.clone();
    predecessor_gap.descriptor.previous_lane_block_height =
        predecessor_gap.descriptor.lane_block_height - 2;
    predecessor_gap.descriptor.descriptor_hash =
        predecessor_gap.descriptor.computed_descriptor_hash();
    predecessor_gap.proposal_hash = predecessor_gap.computed_proposal_hash();
    assert_eq!(
        validate_lane_block_proposal(&predecessor_gap),
        Err(LaneBlockProposalIngressError::InvalidBody)
    );

    let mut missing_predecessor_hash = proposal.clone();
    assert!(
        missing_predecessor_hash
            .descriptor
            .previous_lane_block_height
            > 0
    );
    missing_predecessor_hash
        .descriptor
        .previous_lane_block_descriptor_hash = None;
    missing_predecessor_hash.descriptor.descriptor_hash = missing_predecessor_hash
        .descriptor
        .computed_descriptor_hash();
    missing_predecessor_hash.proposal_hash = missing_predecessor_hash.computed_proposal_hash();
    assert_eq!(
        validate_lane_block_proposal(&missing_predecessor_hash),
        Err(LaneBlockProposalIngressError::InvalidBody),
        "a non-genesis lane block must bind its exact predecessor descriptor"
    );

    let mut overflowing_predecessor = proposal.clone();
    overflowing_predecessor.descriptor.proposal_height = u64::MAX;
    overflowing_predecessor
        .descriptor
        .previous_lane_block_height = u64::MAX;
    overflowing_predecessor.descriptor.lane_block_height = u64::MAX;
    overflowing_predecessor.descriptor.descriptor_hash = overflowing_predecessor
        .descriptor
        .computed_descriptor_hash();
    overflowing_predecessor.proposal_hash = overflowing_predecessor.computed_proposal_hash();
    assert_eq!(
        validate_lane_block_proposal(&overflowing_predecessor),
        Err(LaneBlockProposalIngressError::InvalidBody)
    );
}

#[test]
fn lane_block_proposal_ingress_rejects_shape_and_committee_drift() {
    let keypairs = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let mut validator_set = keypairs.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let proposal = lane_block_proposal(&validator_set);

    let mut empty_work = proposal.clone();
    empty_work.descriptor.accepted_candidate_indices.clear();
    assert_eq!(
        validate_lane_block_proposal(&empty_work),
        Err(LaneBlockProposalIngressError::InvalidBody)
    );

    let mut predecessor_at_genesis = proposal.clone();
    predecessor_at_genesis.descriptor.proposal_height = 1;
    predecessor_at_genesis.descriptor.previous_lane_block_height = 0;
    predecessor_at_genesis.descriptor.lane_block_height = 1;
    predecessor_at_genesis.descriptor.descriptor_hash =
        predecessor_at_genesis.descriptor.computed_descriptor_hash();
    predecessor_at_genesis.proposal_hash = predecessor_at_genesis.computed_proposal_hash();
    assert_eq!(
        validate_lane_block_proposal(&predecessor_at_genesis),
        Err(LaneBlockProposalIngressError::InvalidBody)
    );

    let mut noncanonical = proposal.clone();
    noncanonical.descriptor.validator_set.reverse();
    noncanonical.descriptor.validator_set_hash =
        HashOf::new(&noncanonical.descriptor.validator_set);
    assert_eq!(
        validate_lane_block_proposal(&noncanonical),
        Err(LaneBlockProposalIngressError::ValidatorSetNotCanonical)
    );

    let mut lowered_quorum = proposal.clone();
    lowered_quorum.descriptor.min_quorum -= 1;
    lowered_quorum.descriptor.descriptor_hash =
        lowered_quorum.descriptor.computed_descriptor_hash();
    lowered_quorum.proposal_hash = lowered_quorum.computed_proposal_hash();
    assert_eq!(
        validate_lane_block_proposal(&lowered_quorum),
        Err(LaneBlockProposalIngressError::InvalidBody),
        "a self-consistent proposal must not lower the canonical committee threshold"
    );

    let mut duplicate = proposal.clone();
    duplicate.descriptor.validator_set = vec![validator_set[0].clone(), validator_set[0].clone()];
    duplicate.descriptor.validator_count = 2;
    duplicate.descriptor.min_quorum = 2;
    duplicate.descriptor.validator_set_hash = HashOf::new(&duplicate.descriptor.validator_set);
    assert_eq!(
        validate_lane_block_proposal(&duplicate),
        Err(LaneBlockProposalIngressError::DuplicateValidator)
    );
}

#[test]
fn lane_block_consensus_rejects_work_above_global_merge_capacity() {
    let keypairs = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let mut validator_set = keypairs.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let indices = (0..u64::try_from(MAX_LANE_EXECUTABLE_ENTRYPOINTS)
        .expect("entrypoint ceiling fits u64"))
        .collect::<Vec<_>>();
    let hashes = indices
        .iter()
        .map(|index| Hash::new(index.to_le_bytes()))
        .collect::<Vec<_>>();

    let mut at_limit = lane_block_proposal(&validator_set);
    at_limit.descriptor.accepted_candidate_indices = indices.clone();
    at_limit.descriptor.accepted_transaction_hashes = hashes.clone();
    at_limit.descriptor.descriptor_hash = at_limit.descriptor.computed_descriptor_hash();
    at_limit.proposal_hash = at_limit.computed_proposal_hash();
    validate_lane_block_proposal(&at_limit)
        .expect("a lane proposal at the global merge entrypoint ceiling is admissible");

    let mut above_limit = at_limit;
    above_limit
        .descriptor
        .accepted_candidate_indices
        .push(u64::try_from(MAX_LANE_EXECUTABLE_ENTRYPOINTS).expect("ceiling fits u64"));
    above_limit
        .descriptor
        .accepted_transaction_hashes
        .push(Hash::new(b"above-global-merge-entrypoint-ceiling"));
    above_limit.descriptor.descriptor_hash = above_limit.descriptor.computed_descriptor_hash();
    above_limit.proposal_hash = above_limit.computed_proposal_hash();
    assert_eq!(
        validate_lane_block_proposal(&above_limit),
        Err(LaneBlockProposalIngressError::InvalidBody)
    );

    let mut oversized_vote = vote_body(&validator_set);
    oversized_vote.accepted_candidate_indices = above_limit.descriptor.accepted_candidate_indices;
    oversized_vote.accepted_transaction_hashes = above_limit.descriptor.accepted_transaction_hashes;
    assert_eq!(
        validate_lane_block_vote_body_shape(&oversized_vote),
        Err(LaneBlockVoteIngressError::InvalidBody)
    );
}

#[test]
fn lane_block_proposal_ingress_rejects_hash_drift() {
    let keypairs = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let mut validator_set = keypairs.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let proposal = lane_block_proposal(&validator_set);

    let mut validator_hash_drift = proposal.clone();
    validator_hash_drift.descriptor.validator_set_hash =
        HashOf::from_untyped_unchecked(Hash::prehashed([0x70; Hash::LENGTH]));
    assert_eq!(
        validate_lane_block_proposal(&validator_hash_drift),
        Err(LaneBlockProposalIngressError::ValidatorSetHashMismatch)
    );

    let mut descriptor_hash_drift = proposal.clone();
    descriptor_hash_drift.descriptor.descriptor_hash = Hash::prehashed([0x71; Hash::LENGTH]);
    assert_eq!(
        validate_lane_block_proposal(&descriptor_hash_drift),
        Err(LaneBlockProposalIngressError::DescriptorHashMismatch)
    );

    let mut proposal_hash_drift = proposal;
    proposal_hash_drift.proposal_hash = Hash::prehashed([0x72; Hash::LENGTH]);
    assert_eq!(
        validate_lane_block_proposal(&proposal_hash_drift),
        Err(LaneBlockProposalIngressError::ProposalHashMismatch)
    );
}

#[test]
fn lane_block_vote_ingress_accepts_matching_signed_bls_vote() {
    let (keys, validator_set) = two_validator_set();
    let body = vote_body(&validator_set);
    let vote = signed_vote(&body, &keys[0]);

    vote.validate_ingress(CertPhase::Prepare)
        .expect("valid signed lane block vote");
}

#[test]
fn lane_block_vote_explicit_none_roundtrips_and_omission_fails_closed() {
    #[derive(Encode)]
    struct LegacyLaneBlockVoteV1 {
        body: LaneBlockVoteBodyV1,
        signer: PeerId,
        bls_signature: Vec<u8>,
    }

    let (keys, validator_set) = two_validator_set();
    let vote = signed_vote(&vote_body(&validator_set), &keys[0]);
    assert_eq!(vote.payload_availability_vote, None);

    let legacy = LegacyLaneBlockVoteV1 {
        body: vote.body.clone(),
        signer: vote.signer.clone(),
        bls_signature: vote.bls_signature.clone(),
    };
    let legacy_bytes = legacy.encode();
    assert!(
        LaneBlockVoteV1::decode(&mut legacy_bytes.as_slice()).is_err(),
        "the former vote layout without an explicit READY field must fail closed"
    );

    let mut value =
        norito::json::to_value(&vote).expect("encode vote with explicit None READY vote");
    {
        let fields = value.as_object_mut().expect("lane vote JSON object");
        assert_eq!(
            fields.get("payload_availability_vote"),
            Some(&norito::json::Value::Null),
            "None must remain an explicit wire field"
        );
    }
    let decoded = norito::json::from_value::<LaneBlockVoteV1>(value.clone())
        .expect("explicit None READY vote must round-trip");
    assert_eq!(decoded, vote);
    assert_eq!(decoded.payload_availability_vote, None);

    assert!(
        value
            .as_object_mut()
            .expect("lane vote JSON object")
            .remove("payload_availability_vote")
            .is_some()
    );
    assert!(
        norito::json::from_value::<LaneBlockVoteV1>(value).is_err(),
        "a lane vote omitting payload_availability_vote must fail closed"
    );
}

#[test]
fn lane_block_vote_and_qc_ingress_require_nonzero_proposal_height() {
    let (keys, validator_set) = two_validator_set();

    let mut highest_body = vote_body(&validator_set);
    highest_body.proposal_height = 1;
    highest_body.lane_block_height = u64::MAX;
    let highest_votes = [
        signed_vote(&highest_body, &keys[0]),
        signed_vote(&highest_body, &keys[1]),
    ];
    for vote in &highest_votes {
        vote.validate_ingress(CertPhase::Prepare)
            .expect("maximal lane height is independent of proposal height");
    }
    let highest_qc = aggregate_lane_block_votes_to_qc(highest_body, validator_set, &highest_votes)
        .expect("maximal lane-height QC");
    validate_lane_block_qc(&highest_qc)
        .expect("maximal lane-height QC is valid at non-zero proposal height");

    let mut zero_proposal_body = vote_body(&highest_qc.validator_set);
    zero_proposal_body.proposal_height = 0;
    let zero_proposal_vote = signed_vote(&zero_proposal_body, &keys[0]);
    assert_eq!(
        zero_proposal_vote.validate_ingress(CertPhase::Prepare),
        Err(LaneBlockVoteIngressError::InvalidBody)
    );
    let mut zero_proposal_qc = highest_qc.clone();
    zero_proposal_qc.body.proposal_height = 0;
    assert_eq!(
        validate_lane_block_qc(&zero_proposal_qc),
        Err(LaneBlockQcIngressError::InvalidBody)
    );
}

#[test]
fn lane_block_vote_ingress_rejects_phase_algorithm_and_signature_drift() {
    let bls = checked_bls_keypair(1);
    let other = checked_bls_keypair(2);
    let ed25519 = checked_ed25519_keypair(3);
    let mut validator_set = [peer(&bls), peer(&other)].to_vec();
    validator_set.sort();
    let body = vote_body(&validator_set);
    let vote = signed_vote(&body, &bls);

    assert_eq!(
        vote.validate_ingress(CertPhase::Commit),
        Err(LaneBlockVoteIngressError::PhaseMismatch {
            expected: CertPhase::Commit,
            actual: CertPhase::Prepare,
        })
    );
    vote.validate_ingress(CertPhase::Prepare)
        .expect("valid signed lane block vote should not depend on transport sender");

    let mut non_bls = signed_vote(&body, &ed25519);
    non_bls.signer = peer(&ed25519);
    assert_eq!(
        non_bls.validate_ingress(CertPhase::Prepare),
        Err(LaneBlockVoteIngressError::SignerNotBlsNormal)
    );

    let mut bad_signature = vote;
    bad_signature.bls_signature = signed_vote(&body, &other).bls_signature;
    assert_eq!(
        bad_signature.validate_ingress(CertPhase::Prepare),
        Err(LaneBlockVoteIngressError::InvalidSignature)
    );
}

#[test]
fn aggregate_lane_block_votes_builds_sorted_bitmap_and_signature() {
    let keys = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
        checked_bls_keypair(4),
    ];
    let mut validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let body = vote_body(&validator_set);
    let vote_a = signed_vote(&body, &keys[0]);
    let vote_c = signed_vote(&body, &keys[2]);
    let vote_d = signed_vote(&body, &keys[3]);

    let qc = aggregate_lane_block_votes_to_qc(
        body.clone(),
        validator_set.clone(),
        &[vote_c.clone(), vote_a.clone(), vote_d.clone()],
    )
    .expect("lane block QC");

    let expected_signer_indices = [vote_a.signer, vote_c.signer, vote_d.signer]
        .into_iter()
        .map(|signer| {
            validator_set
                .iter()
                .position(|validator| validator == &signer)
                .expect("signer in validator set")
        })
        .collect::<Vec<_>>();
    let mut expected_bitmap = vec![0_u8; validator_set.len().div_ceil(8)];
    for index in expected_signer_indices {
        expected_bitmap[index / 8] |= 1_u8 << (index % 8);
    }
    assert_eq!(qc.signers_bitmap, expected_bitmap);
    assert_eq!(qc.body, body);
    assert_eq!(qc.validator_set_hash, HashOf::new(&validator_set));
    assert!(!qc.bls_aggregate_signature.is_empty());
}

#[test]
fn lane_block_qc_preserves_sparse_high_index_signer_order() {
    let mut keys = (1_u8..=10).map(checked_bls_keypair).collect::<Vec<_>>();
    keys.sort_by_key(peer);
    let validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    let body = vote_body(&validator_set);
    let signer_indices = [0_usize, 1, 2, 3, 4, 8, 9];
    let votes = signer_indices
        .into_iter()
        .map(|index| signed_vote(&body, &keys[index]))
        .collect::<Vec<_>>();

    let qc = aggregate_lane_block_votes_to_qc(body, validator_set, &votes)
        .expect("exact-threshold sparse lane block QC");
    assert_eq!(qc.signers_bitmap, vec![0b0001_1111, 0b0000_0011]);
    validate_lane_block_qc_aggregate(&qc, &signer_pops(&keys))
        .expect("bitmap order must select the matching key and PoP at every index");

    let mut high_padding_bit = qc;
    high_padding_bit.signers_bitmap[1] |= 0b1000_0000;
    assert_eq!(
        validate_lane_block_qc(&high_padding_bit),
        Err(LaneBlockQcIngressError::SignerBitmapOutOfRange)
    );
}

#[test]
fn lane_block_qc_ingress_accepts_aggregate_shape() {
    let (keys, validator_set) = three_validator_set();
    let body = vote_body(&validator_set);
    let vote_a = signed_vote(&body, &keys[0]);
    let vote_b = signed_vote(&body, &keys[1]);
    let vote_c = signed_vote(&body, &keys[2]);
    let qc = aggregate_lane_block_votes_to_qc(body, validator_set, &[vote_a, vote_b, vote_c])
        .expect("lane block QC");

    validate_lane_block_qc(&qc).expect("QC ingress shape is valid");
}

#[test]
fn lane_block_qc_aggregate_verifier_requires_valid_pops_and_signature() {
    let (keys, validator_set) = three_validator_set();
    let body = vote_body(&validator_set);
    let vote_a = signed_vote(&body, &keys[0]);
    let vote_b = signed_vote(&body, &keys[1]);
    let vote_c = signed_vote(&body, &keys[2]);
    let qc = aggregate_lane_block_votes_to_qc(
        body,
        validator_set.clone(),
        &[vote_a.clone(), vote_b, vote_c],
    )
    .expect("lane block QC");
    let pops = signer_pops(&keys);

    validate_lane_block_qc_aggregate(&qc, &pops).expect("QC aggregate verifies with signer PoPs");

    let mut missing_pop = pops.clone();
    missing_pop.remove(vote_a.signer.public_key());
    assert_eq!(
        validate_lane_block_qc_aggregate(&qc, &missing_pop),
        Err(LaneBlockQcIngressError::SignerPopMissing)
    );

    let mut invalid_pop = pops.clone();
    invalid_pop.insert(vote_a.signer.public_key().clone(), vec![0xA5; 96]);
    assert_eq!(
        validate_lane_block_qc_aggregate(&qc, &invalid_pop),
        Err(LaneBlockQcIngressError::SignerPopInvalid)
    );

    let mut forged_signature = qc;
    forged_signature.bls_aggregate_signature[0] ^= 0x01;
    assert_eq!(
        validate_lane_block_qc_aggregate(&forged_signature, &pops),
        Err(LaneBlockQcIngressError::AggregateSignatureInvalid)
    );
}

#[test]
fn lane_block_qc_ingress_rejects_adversarial_shapes() {
    let (keys, validator_set) = three_validator_set();
    let body = vote_body(&validator_set);
    let vote_a = signed_vote(&body, &keys[0]);
    let vote_b = signed_vote(&body, &keys[1]);
    let vote_c = signed_vote(&body, &keys[2]);
    let qc = aggregate_lane_block_votes_to_qc(
        body.clone(),
        validator_set.clone(),
        &[vote_a, vote_b, vote_c],
    )
    .expect("lane block QC");

    let mut hash_drift = qc.clone();
    hash_drift.validator_set_hash =
        HashOf::from_untyped_unchecked(Hash::prehashed([0x81; Hash::LENGTH]));
    assert_eq!(
        validate_lane_block_qc(&hash_drift),
        Err(LaneBlockQcIngressError::ValidatorSetHashMismatch)
    );

    let mut short_bitmap = qc.clone();
    short_bitmap.signers_bitmap.clear();
    assert_eq!(
        validate_lane_block_qc(&short_bitmap),
        Err(LaneBlockQcIngressError::SignerBitmapLengthMismatch)
    );

    let mut out_of_range = qc.clone();
    out_of_range.signers_bitmap = vec![0b0000_1111];
    assert_eq!(
        validate_lane_block_qc(&out_of_range),
        Err(LaneBlockQcIngressError::SignerBitmapOutOfRange)
    );

    let mut below_quorum = qc.clone();
    below_quorum.signers_bitmap = vec![0b0000_0001];
    assert_eq!(
        validate_lane_block_qc(&below_quorum),
        Err(LaneBlockQcIngressError::QuorumNotMet)
    );

    let mut missing_signature = qc;
    missing_signature.bls_aggregate_signature.clear();
    assert_eq!(
        validate_lane_block_qc(&missing_signature),
        Err(LaneBlockQcIngressError::AggregateSignatureMissing)
    );
}

#[test]
fn lane_block_session_cache_accepts_out_of_order_artifacts() {
    let (keys, validator_set, proposal) = three_validator_proposal();
    let body = proposal.vote_body(CertPhase::Prepare);
    let vote_a = signed_vote(&body, &keys[0]);
    let vote_b = signed_vote(&body, &keys[1]);
    let vote_c = signed_vote(&body, &keys[2]);
    let qc = aggregate_lane_block_votes_to_qc(
        body,
        validator_set.clone(),
        &[vote_a.clone(), vote_b, vote_c],
    )
    .expect("lane block QC");
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_vote(vote_a.clone(), Some(&vote_a.signer)));
    assert_session_inserted(cache.insert_qc(qc));
    assert_session_inserted(cache.insert_proposal(proposal.clone()));

    let session = cache.get(&key).expect("session cached");
    assert_eq!(session.proposal.as_ref(), Some(&proposal));
    assert_eq!(session.prepare_votes.len(), 1);
    assert!(session.prepare_qc.is_some());
    assert!(session.commit_votes.is_empty());
    assert!(session.commit_qc.is_none());
}

#[test]
fn lane_block_session_cache_seals_qc_when_vote_quorum_arrives() {
    let (keys, _validator_set, proposal) = two_validator_proposal();
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let prepare_body = proposal.vote_body(CertPhase::Prepare);
    let prepare_vote_a = signed_vote(&prepare_body, &keys[0]);
    let prepare_vote_b = signed_vote(&prepare_body, &keys[1]);
    let commit_body = proposal.vote_body(CertPhase::Commit);
    let commit_vote_a = signed_vote(&commit_body, &keys[0]);
    let commit_vote_b = signed_vote(&commit_body, &keys[1]);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_session_inserted(
        cache.insert_vote(prepare_vote_a.clone(), Some(&prepare_vote_a.signer)),
    );
    assert!(
        cache
            .get(&key)
            .expect("session cached")
            .prepare_qc
            .is_none(),
        "below-quorum prepare votes must not seal a QC"
    );
    assert_session_inserted(
        cache.insert_vote(prepare_vote_b.clone(), Some(&prepare_vote_b.signer)),
    );
    let prepare_qc = cache
        .get(&key)
        .expect("session cached")
        .prepare_qc
        .as_ref()
        .expect("prepare QC sealed from quorum votes");
    assert_eq!(prepare_qc.body.phase, CertPhase::Prepare);
    validate_lane_block_qc_aggregate(prepare_qc, &pops)
        .expect("sealed prepare QC aggregate verifies");

    assert_session_inserted(cache.insert_vote(commit_vote_a.clone(), Some(&commit_vote_a.signer)));
    assert!(
        cache.get(&key).expect("session cached").commit_qc.is_none(),
        "below-quorum commit votes must not seal a QC"
    );
    assert_session_inserted(cache.insert_vote(commit_vote_b.clone(), Some(&commit_vote_b.signer)));
    let commit_qc = cache
        .get(&key)
        .expect("session cached")
        .commit_qc
        .as_ref()
        .expect("commit QC sealed from quorum votes");
    assert_eq!(commit_qc.body.phase, CertPhase::Commit);
    validate_lane_block_qc_aggregate(commit_qc, &pops)
        .expect("sealed commit QC aggregate verifies");

    let sealed = cache.drain_newly_sealed_qcs();
    assert_eq!(
        sealed.len(),
        2,
        "sealed prepare and commit QCs should be drained once"
    );
    assert_eq!(sealed[0].body.phase, CertPhase::Prepare);
    assert_eq!(sealed[1].body.phase, CertPhase::Commit);
    assert!(
        cache.drain_newly_sealed_qcs().is_empty(),
        "drained sealed QCs must not be emitted again"
    );
}

#[test]
fn lane_block_session_cache_drains_committed_session_once_from_sealed_qcs() {
    let (keys, _validator_set, proposal) = two_validator_proposal();
    let prepare_body = proposal.vote_body(CertPhase::Prepare);
    let prepare_vote_a = signed_vote(&prepare_body, &keys[0]);
    let prepare_vote_b = signed_vote(&prepare_body, &keys[1]);
    let commit_body = proposal.vote_body(CertPhase::Commit);
    let commit_vote_a = signed_vote(&commit_body, &keys[0]);
    let commit_vote_b = signed_vote(&commit_body, &keys[1]);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_session_inserted(
        cache.insert_vote(prepare_vote_a.clone(), Some(&prepare_vote_a.signer)),
    );
    assert_session_inserted(
        cache.insert_vote(prepare_vote_b.clone(), Some(&prepare_vote_b.signer)),
    );
    assert!(
        cache.drain_committed_sessions().is_empty(),
        "prepare QC alone is not enough to execute a lane block"
    );
    assert_session_inserted(cache.insert_vote(commit_vote_a.clone(), Some(&commit_vote_a.signer)));
    assert_session_inserted(cache.insert_vote(commit_vote_b.clone(), Some(&commit_vote_b.signer)));

    let committed = cache.drain_committed_sessions();
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0].proposal, proposal);
    assert_eq!(committed[0].prepare_qc.body.phase, CertPhase::Prepare);
    assert_eq!(committed[0].commit_qc.body.phase, CertPhase::Commit);
    validate_lane_block_qc_aggregate(&committed[0].prepare_qc, &pops)
        .expect("drained prepare QC verifies");
    validate_lane_block_qc_aggregate(&committed[0].commit_qc, &pops)
        .expect("drained commit QC verifies");
    assert!(
        cache.drain_committed_sessions().is_empty(),
        "committed sessions must be drained once"
    );
}
