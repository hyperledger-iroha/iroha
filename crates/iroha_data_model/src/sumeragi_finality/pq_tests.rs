//! Synthetic execution data with real native certificates and ML-DSA-65 signatures.

use super::*;
use crate::sumeragi_finality::{
    KeyedStateRoot, test_fixtures::NativeFinalityFixture, tests::Fixture,
};
use iroha_crypto::{Hash, HashOf, KeyPair};

fn signers(seed: u8, size: u8) -> Vec<KeyPair> {
    (0..size)
        .map(|offset| KeyPair::try_from_seed(vec![seed + offset; 32], Algorithm::MlDsa).unwrap())
        .collect()
}

fn public(keys: &[KeyPair]) -> Vec<PublicKey> {
    keys.iter().map(|pair| pair.public_key().clone()).collect()
}

fn sign(keys: &[KeyPair], message: &[u8; 48]) -> Vec<(u8, Signature)> {
    keys.iter()
        .take(quorum(keys.len()))
        .enumerate()
        .map(|(index, key)| {
            (
                u8::try_from(index).unwrap(),
                Signature::try_new(key.private_key(), message).unwrap(),
            )
        })
        .collect()
}

fn selected(
    fixture: &NativeFinalityFixture,
    keys: &[KeyPair],
) -> Result<SumeragiPqVerifierV1, FinalityReadError> {
    SumeragiPqVerifierV1::new(
        fixture.genesis(),
        fixture.network_id(),
        fixture.chain_id(),
        fixture.genesis_proof().committee.clone(),
        public(keys),
    )
}

#[test]
fn native_pq_finality_requires_an_ml_dsa_signed_genesis() {
    let keys = signers(11, 4);
    let chain = "native-pq-genesis";
    let pq = NativeFinalityFixture::start_pq(chain);
    let mut verifier = selected(&pq, &keys).unwrap();
    verifier.verify_genesis(pq.genesis_proof()).unwrap();
    assert!(verifier.native_is_mldsa());

    // Keep the identical native validator keys and valid proofs of possession.
    // A well-formed classical genesis cannot bootstrap this release profile.
    let classical =
        NativeFinalityFixture::start_with_suite(chain, 1, Algorithm::MlDsa, Algorithm::Ed25519);
    assert_eq!(
        pq.genesis_proof().committee,
        classical.genesis_proof().committee
    );
    assert!(selected(&classical, &keys).is_err());
}

#[test]
fn native_votes_and_epoch_beacon_are_independent_genesis_properties() {
    let keys = signers(11, 4);
    let chain = "native-epoch-beacon";
    let fixed = NativeFinalityFixture::start_pq(chain);
    let mixed = NativeFinalityFixture::start_mldsa_npos(chain);
    assert_eq!(
        fixed.genesis_proof().committee,
        mixed.genesis_proof().committee
    );
    let verifier = selected(&fixed, &keys).unwrap();
    assert!(!verifier.requires_bls_epoch_beacon());
    verifier.require_native_mldsa_without_bls_beacon().unwrap();

    // The generic verifier still authenticates a mixed deployment. The signed
    // mode alone distinguishes these identical validator rosters at installation.
    let mut verifier = selected(&mixed, &keys).unwrap();
    assert!(verifier.native_is_mldsa());
    assert!(verifier.requires_bls_epoch_beacon());
    assert!(verifier.require_native_mldsa_without_bls_beacon().is_err());
    verifier.verify_genesis(mixed.genesis_proof()).unwrap();
    assert_eq!(verifier.authenticated_height(), Some(1));

    let classical = NativeFinalityFixture::start(chain);
    let verifier = selected(&classical, &keys).unwrap();
    assert!(!verifier.requires_bls_epoch_beacon());
    assert!(verifier.require_native_mldsa_without_bls_beacon().is_err());
}

#[test]
fn selected_global_genesis_and_exact_initial_assignment_are_mandatory() {
    let fixture = NativeFinalityFixture::new();
    let keys = signers(11, 4);
    let pins = public(&keys);
    let new = |network, chain: &str, pins| {
        SumeragiPqVerifierV1::new(
            fixture.genesis(),
            network,
            chain,
            fixture.genesis_proof().committee.clone(),
            pins,
        )
    };
    let network = fixture.network_id();
    let chain = fixture.chain_id();
    let foreign = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"other")));
    assert!(new(foreign, chain, pins.clone()).is_err());
    for bad_chain in ["", "chain\n", &"c".repeat(1025)] {
        assert!(new(network, bad_chain, pins.clone()).is_err());
    }
    assert!(new(network, chain, pins[..3].to_vec()).is_err());
    let mut duplicate = pins.clone();
    duplicate[3] = duplicate[0].clone();
    assert!(new(network, chain, duplicate).is_err());
    let mut wrong_suite = pins.clone();
    wrong_suite[3] = fixture.genesis_proof().committee[3].public_key.clone();
    assert!(new(network, chain, wrong_suite).is_err());
    let private = NativeFinalityFixture::start_with_scope(
        "private",
        SumeragiRootScope::Dataspace {
            parent_network_id: network,
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(5),
        },
    );
    assert!(selected(&private, &keys).is_err());

    let mut verifier = new(network, chain, pins.clone()).unwrap();
    let genesis = fixture.genesis_proof();
    let successor = fixture.latest();
    assert!(verifier.challenge(successor, None).is_err());
    assert!(verifier.verify(successor, None, &[]).is_err());
    assert!(verifier.verify_genesis(successor).is_err());
    assert!(verifier.verify_genesis(private.genesis_proof()).is_err());
    assert_eq!(verifier.authenticated_height(), None);
    assert_eq!(verifier.tip_digest(), None);
    verifier.verify_genesis(genesis).unwrap();
    assert!(verifier.verify_genesis(genesis).is_err());
    assert!(verifier.challenge(genesis, None).is_err());
    assert!(verifier.verify_retained_tip(genesis).is_err());
    assert!(verifier.verify_retained_tip(successor).is_err());
    assert_eq!(verifier.authenticated_height(), Some(1));
    let mut wrong_chain = new(network, "another-chain", pins).unwrap();
    wrong_chain.verify_genesis(genesis).unwrap();
    assert_ne!(verifier.tip_digest(), wrong_chain.tip_digest());
    assert!(wrong_chain.challenge(successor, None).is_err());
}

#[test]
fn equivalent_native_quorums_and_distinct_pq_quorums_retain_one_decision() {
    let fixture = Fixture::new();
    let keys = signers(21, 4);
    let mut verifier = SumeragiPqVerifierV1::new(
        &fixture.genesis,
        fixture.network,
        fixture.verifier().chain_id(),
        fixture.validators.clone(),
        public(&keys),
    )
    .unwrap();
    verifier.verify_genesis(&fixture.first).unwrap();
    let proof = &fixture.second;
    let alternate = fixture.alternate();
    assert_ne!(alternate.block_wire, proof.block_wire);
    let challenge = verifier.challenge(proof, None).unwrap();
    assert_eq!(challenge.height(), 2);
    assert_eq!(challenge.network_id(), fixture.network);
    assert_eq!(challenge.keys(), public(&keys));
    assert_eq!(challenge.committee(), fixture.validators);
    assert_eq!(challenge.quorum(), 3);
    let message = challenge.message();
    assert_eq!(
        verifier.challenge(&alternate, None).unwrap().message(),
        message
    );
    let votes = sign(&keys, message);
    let mut other = verifier.clone();
    let mut other_votes = votes[1..].to_vec();
    other_votes.push((
        3,
        Signature::try_new(keys[3].private_key(), message).unwrap(),
    ));
    other.verify(&alternate, None, &other_votes).unwrap();
    verifier.verify(proof, None, &votes).unwrap();
    assert_eq!(verifier.tip_digest(), Some(message));
    assert_eq!(other.tip_digest(), Some(message));
    let retained = verifier.verify_retained_tip(&alternate).unwrap();
    assert_eq!(retained.height(), 2);
    assert!(verifier.verify(proof, None, &votes).is_err());
    assert!(verifier.challenge(&alternate, None).is_err());
    let mut altered = alternate;
    altered.committee.swap(1, 2);
    assert!(verifier.verify_retained_tip(&altered).is_err());
    // Even a valid native witness must reconstitute the exact retained PQ transcript.
    other.tip.as_mut().unwrap().parent[0] ^= 1;
    assert!(other.verify_retained_tip(proof).is_err());
}

#[test]
fn exact_quorum_refuses_duplicate_surplus_unsorted_unknown_short_or_invalid_votes() {
    let keys = signers(31, 4);
    let pins = public(&keys);
    let message = [0x5c; 48];
    let votes = sign(&keys, &message);
    verify_votes(&pins, &message, &votes).unwrap();
    assert!(verify_votes(&pins, &message, &votes[..2]).is_err());
    let mut surplus = votes.clone();
    surplus.push((
        3,
        Signature::try_new(keys[3].private_key(), &message).unwrap(),
    ));
    assert!(verify_votes(&pins, &message, &surplus).is_err());
    let mut unsorted = votes.clone();
    unsorted.swap(0, 1);
    assert!(verify_votes(&pins, &message, &unsorted).is_err());
    let mut duplicate = votes.clone();
    duplicate[1] = duplicate[0].clone();
    assert!(verify_votes(&pins, &message, &duplicate).is_err());
    let mut unknown = votes.clone();
    unknown[2].0 = u8::MAX;
    assert!(verify_votes(&pins, &message, &unknown).is_err());
    let mut truncated = votes.clone();
    truncated[1].1 = Signature::from_bytes(&votes[1].1.payload()[..20]);
    assert!(verify_votes(&pins, &message, &truncated).is_err());
    let mut unrelated = votes.clone();
    unrelated[1].1 = votes[2].1.clone();
    assert!(verify_votes(&pins, &message, &unrelated).is_err());
    assert!(verify_votes(&pins, &[0; 48], &votes).is_err());
}

#[test]
fn complete_native_result_and_every_pinned_key_change_the_challenge() {
    let mut fixture = NativeFinalityFixture::start("pq-selected-chain");
    let mut other = fixture.clone();
    let block = fixture.block_with_submitted_work(fixture.next_header());
    let proof = fixture.certify_with_world_root(block.clone(), KeyedStateRoot([41; 32]));
    let altered = other.certify_with_world_root(block, KeyedStateRoot([42; 32]));
    assert_eq!(proof.block_header, altered.block_header);
    let keys = signers(41, 4);
    let mut verifier = selected(&fixture, &keys).unwrap();
    verifier.verify_genesis(fixture.genesis_proof()).unwrap();
    let genesis = verifier.tip_digest().copied();
    let challenge = verifier.challenge(&proof, None).unwrap();
    let message = challenge.message();
    assert_ne!(
        message,
        verifier.challenge(&altered, None).unwrap().message()
    );
    let votes = sign(&keys, message);
    assert!(verifier.verify(&altered, None, &votes).is_err());
    assert_eq!(verifier.tip_digest().copied(), genesis);
    assert_eq!(verifier.authenticated_height(), Some(1));
    // Change only the key which did not sign. A subset must not select a different roster.
    let mut different = signers(41, 4);
    different[3] = signers(69, 1).pop().unwrap();
    let mut foreign = selected(&fixture, &different).unwrap();
    foreign.verify_genesis(fixture.genesis_proof()).unwrap();
    assert_ne!(foreign.tip_digest().copied(), genesis);
    assert!(foreign.verify(&proof, None, &votes).is_err());
    let mut broken = proof.clone();
    broken.block_wire.pop();
    assert!(verifier.verify(&broken, None, &votes).is_err());
    verifier.verify(&proof, None, &votes).unwrap();
    assert!(verifier.verify_retained_tip(&altered).is_err());
}

#[test]
fn incumbent_quorums_ratify_two_exact_native_epoch_transitions() {
    let (fixture, proofs) = NativeFinalityFixture::short_npos_four_seven_four_chain();
    let first = signers(51, 4);
    let middle = signers(61, 7);
    let last = signers(71, 4);
    let mut verifier = selected(&fixture, &first).unwrap();
    verifier.verify_genesis(&proofs[0]).unwrap();
    assert!(
        verifier
            .challenge(&proofs[2], Some(&public(&middle)))
            .is_err()
    );
    for proof in &proofs[1..] {
        let height = proof.height();
        let incumbent = match height {
            2..=6 => &first,
            7..=9 => &middle,
            10 => &last,
            _ => unreachable!(),
        };
        let transition = match height {
            3 => Some(public(&first)),
            6 => Some(public(&middle)),
            9 => Some(public(&last)),
            _ => None,
        };
        let next = transition.as_deref();
        let challenge = verifier.challenge(proof, next).unwrap();
        assert_eq!(challenge.keys(), public(incumbent));
        assert_eq!(challenge.committee(), proof.committee);
        let votes = sign(incumbent, challenge.message());
        let previous = verifier.tip_digest().copied();
        if let Some(keys) = next {
            assert!(verifier.challenge(proof, None).is_err());
            assert!(verifier.challenge(proof, Some(&keys[..3])).is_err());
            let mut invalid = keys.to_vec();
            invalid[0] = invalid[1].clone();
            assert!(verifier.challenge(proof, Some(&invalid)).is_err());
            let mut swapped = keys.to_vec();
            swapped.swap(0, 1);
            assert!(verifier.verify(proof, Some(&swapped), &votes).is_err());
        } else {
            assert!(verifier.challenge(proof, Some(challenge.keys())).is_err());
        }
        if height == 7 || height == 10 {
            let wrong = sign(
                &signers(90, u8::try_from(incumbent.len()).unwrap()),
                challenge.message(),
            );
            assert!(verifier.verify(proof, next, &wrong).is_err());
        }
        assert_eq!(verifier.authenticated_height(), Some(height - 1));
        assert_eq!(verifier.tip_digest().copied(), previous);
        verifier.verify(proof, next, &votes).unwrap();
        assert_eq!(verifier.keys(), challenge.keys());
        assert_eq!(verifier.tip_digest(), Some(challenge.message()));
        verifier.verify_retained_tip(proof).unwrap();
        let prior = &proofs[usize::try_from(height - 2).unwrap()];
        assert!(verifier.verify_retained_tip(prior).is_err());
    }
    assert_eq!(verifier.authenticated_height(), Some(10));
}

#[test]
fn voting_upgrade_authenticates_both_sides_without_relabelling_the_root() {
    let (fixture, proofs) = NativeFinalityFixture::short_npos_voting_upgrade_chain();
    let incumbents = signers(141, 4);
    let successors = signers(151, 4);
    let mut verifier = selected(&fixture, &incumbents).unwrap();
    verifier.verify_genesis(&proofs[0]).unwrap();
    assert_eq!(proofs.len(), 10);
    for proof in &proofs[1..] {
        let height = proof.height();
        let next = match height {
            3 | 6 => Some(public(&incumbents)),
            9 => Some(public(&successors)),
            _ => None,
        };
        let challenge = verifier.challenge(proof, next.as_deref()).unwrap();
        if next.is_some() {
            let successor = &proofs[height as usize].committee;
            assert!(
                challenge
                    .successor_validators()
                    .unwrap()
                    .iter()
                    .eq(successor.iter().map(|member| &member.public_key))
            );
        } else {
            assert!(challenge.successor_validators().is_none());
        }
        let (correct, wrong) = if height <= 9 {
            (&incumbents, &successors)
        } else {
            (&successors, &incumbents)
        };
        assert!(
            verifier
                .verify(proof, next.as_deref(), &sign(wrong, challenge.message()))
                .is_err()
        );
        assert_eq!(verifier.authenticated_height(), Some(height - 1));
        verifier
            .verify(proof, next.as_deref(), &sign(correct, challenge.message()))
            .unwrap();
        verifier.verify_retained_tip(proof).unwrap();
        let tip = verifier.tip.as_ref().unwrap();
        assert_eq!(tip.voting == Algorithm::MlDsa, height >= 10);
        assert_eq!(tip.next_voting == Algorithm::MlDsa, height >= 9);
        assert!(!verifier.native_is_mldsa());
        assert!(verifier.requires_bls_epoch_beacon());
        assert!(verifier.require_native_mldsa_without_bls_beacon().is_err());
    }
}

// Use the private root-validation path so the exported constructor always
// requires the exact public Taira genesis, including in test builds.
fn fixture_migration(
    fixture: &NativeFinalityFixture,
    height: u64,
    result: [u8; 32],
    keys: Vec<PublicKey>,
) -> Result<SumeragiPqVerifierV1, FinalityReadError> {
    SumeragiPqVerifierV1::from_root(
        fixture.genesis(),
        fixture.network_id(),
        fixture.chain_id(),
        fixture.genesis_proof().committee.clone(),
        keys,
        Some((height, result)),
    )
}

#[test]
fn taira_migration_rejects_foreign_roots_and_ineligible_consensus() {
    let network: NetworkId =
        "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774"
            .parse()
            .unwrap();
    assert_eq!(network.as_bytes(), &TAIRA_NETWORK_ID_V1);
    let fixture = NativeFinalityFixture::start_with_mode(
        TAIRA_CHAIN_ID_V1,
        crate::parameter::system::SumeragiConsensusMode::Npos,
    );
    let keys = public(&signers(151, 4));
    let make = |network, chain| {
        SumeragiPqVerifierV1::new_taira_migration(
            fixture.genesis(),
            network,
            chain,
            fixture.genesis_proof().committee.clone(),
            20_000,
            [1; 32],
            keys.clone(),
        )
    };
    assert!(make(fixture.network_id(), TAIRA_CHAIN_ID_V1).is_err());
    assert!(make(network, "foreign").is_err());
    assert!(make(network, TAIRA_CHAIN_ID_V1).is_err());
    assert!(fixture_migration(&fixture, 2, [1; 32], keys.clone()).is_err());
    assert!(fixture_migration(&fixture, 20_000, [0; 32], keys.clone()).is_err());
    assert!(fixture_migration(&fixture, u64::MAX, [1; 32], keys.clone()).is_err());
    for other in [
        NativeFinalityFixture::start(TAIRA_CHAIN_ID_V1),
        NativeFinalityFixture::start_mldsa_npos(TAIRA_CHAIN_ID_V1),
    ] {
        assert!(fixture_migration(&other, 20_000, [1; 32], keys.clone()).is_err());
    }
    let ordinary = selected(&fixture, &signers(151, 4)).unwrap();
    assert!(ordinary.require_taira_mldsa_execution().is_err());
    assert!(ordinary.taira_activation_height().is_none());
    assert!(ordinary.taira_activation_result().is_none());
    assert!(ordinary.taira_initial_execution_keys().is_none());
}

#[test]
fn taira_migration_bootstraps_only_at_the_cut_and_requires_the_first_execution_quorum() {
    let (fixture, proofs) = NativeFinalityFixture::short_npos_voting_upgrade_chain();
    let result = fixture
        .verifier()
        .verify_retained_decision(&proofs[8])
        .unwrap()
        .result()
        .0;
    let execution = signers(151, 4);
    let pins = public(&execution);
    let mut reader = fixture_migration(&fixture, 9, result, pins.clone()).unwrap();
    assert_eq!(reader.taira_activation_height(), Some(9));
    assert_eq!(reader.taira_activation_result(), Some(result));
    assert_eq!(reader.taira_initial_execution_keys(), Some(pins.as_slice()));
    assert!(reader.verify(&proofs[0], None, &[]).is_err());
    assert!(reader.verify(&proofs[1], None, &[]).is_err());
    reader.verify_genesis(&proofs[0]).unwrap();
    assert!(reader.verify_genesis(&proofs[0]).is_err());
    assert!(reader.verify(&proofs[2], None, &[]).is_err());
    let fake = sign(&execution, &[0; 48]);
    for proof in &proofs[1..9] {
        assert!(reader.keys().is_empty());
        assert!(reader.tip_digest().is_none());
        assert!(reader.challenge(proof, None).is_err());
        assert!(reader.verify(proof, Some(&pins), &[]).is_err());
        assert!(reader.verify(proof, None, &fake).is_err());
        assert_eq!(reader.authenticated_height(), Some(proof.height() - 1));
        let native = reader.verify(proof, None, &[]).unwrap();
        assert_eq!(native.height(), proof.height());
        assert!(reader.verify_retained_tip(proof).is_err());
        assert!(reader.require_taira_mldsa_execution().is_err());
        assert!(reader.require_native_mldsa_without_bls_beacon().is_err());
    }
    let cut = *reader.tip_digest().unwrap();
    assert_eq!(reader.keys(), pins.as_slice());
    assert!(reader.challenge(&proofs[8], None).is_err());
    assert!(reader.verify(&proofs[8], None, &[]).is_err());
    let first = &proofs[9];
    let challenge = reader.challenge(first, None).unwrap();
    assert_eq!(challenge.keys(), pins.as_slice());
    assert_eq!(challenge.committee(), first.committee);
    let votes = sign(&execution, challenge.message());
    assert!(reader.verify(first, None, &[]).is_err());
    assert!(reader.verify(first, None, &votes[..2]).is_err());
    assert!(reader.verify(first, None, &fake).is_err());
    assert!(reader.verify(first, Some(&pins), &votes).is_err());
    let mut gap = first.clone();
    gap.block_header.height = std::num::NonZeroU64::new(11).unwrap();
    assert!(reader.verify(&gap, None, &votes).is_err());
    assert_eq!(reader.authenticated_height(), Some(9));
    assert_eq!(reader.tip_digest(), Some(&cut));
    reader.verify(first, None, &votes).unwrap();
    assert_eq!(reader.tip_digest(), Some(challenge.message()));
    assert_eq!(reader.taira_initial_execution_keys(), Some(pins.as_slice()));
    reader.verify_retained_tip(first).unwrap();
    reader.require_taira_mldsa_execution().unwrap();
    assert!(reader.requires_bls_epoch_beacon());
    assert!(!reader.native_is_mldsa());
    assert!(reader.require_native_mldsa_without_bls_beacon().is_err());
    assert!(reader.verify_retained_tip(&proofs[8]).is_err());
}

#[test]
fn taira_current_body_precedes_voting_activation_and_preserves_the_previous_tip_on_error() {
    let (fixture, proofs) = NativeFinalityFixture::short_npos_voting_upgrade_chain();
    let native = fixture.verifier();
    let result = |i: usize| {
        native
            .verify_retained_decision(&proofs[i])
            .unwrap()
            .result()
            .0
    };
    let mut reader = fixture_migration(&fixture, 9, result(8), public(&signers(151, 4))).unwrap();
    reader.verify_genesis(&proofs[0]).unwrap();
    for proof in &proofs[1..7] {
        reader.verify(proof, None, &[]).unwrap();
    }
    // Isolate the current side of the crossing using certified fixture decisions.
    // The public constructor accepts only Taira's independently pinned origin.
    let encoding = TairaEncodingBoundaryV1 {
        network: fixture.network_id(),
        foundation_height: 2,
        foundation_block: proofs[1].block_header.hash(),
        last_archived: 7,
        archived_block: proofs[6].block_header.hash(),
        archived_result: result(6),
        current_block: proofs[7].block_header.hash(),
        current_result: result(7),
    };
    for change_result in [false, true] {
        let mut wrong = encoding;
        if change_result {
            wrong.current_result[0] ^= 1;
        } else {
            wrong.current_block = proofs[8].block_header.hash();
        }
        reader.migration.as_mut().unwrap().encoding = Some(wrong);
        assert!(reader.verify(&proofs[7], None, &[]).is_err());
        assert_eq!(reader.authenticated_height(), Some(7));
        assert!(reader.tip_digest().is_none());
    }
    reader.migration.as_mut().unwrap().encoding = Some(encoding);
    assert!(reader.verify_taira_archive_step(&proofs[7]).is_err());
    reader.verify(&proofs[7], None, &[]).unwrap();
    assert_eq!(reader.authenticated_height(), Some(8));
    assert!(reader.taira_archive_decision().is_none());
    assert!(reader.require_taira_mldsa_execution().is_err());
    assert!(reader.tip_digest().is_none());
    reader.verify(&proofs[8], None, &[]).unwrap();
    assert!(reader.tip_digest().is_some());
    assert!(reader.require_taira_mldsa_execution().is_err());
}

#[test]
fn taira_migration_rejects_wrong_cut_or_pairing_without_advancing() {
    let (fixture, proofs) = NativeFinalityFixture::short_npos_voting_upgrade_chain();
    let result = fixture
        .verifier()
        .verify_retained_decision(&proofs[8])
        .unwrap()
        .result()
        .0;
    let execution = signers(151, 4);
    let pins = public(&execution);
    let before_cut = |height, result, keys| {
        let mut reader = fixture_migration(&fixture, height, result, keys).unwrap();
        reader.verify_genesis(&proofs[0]).unwrap();
        for proof in &proofs[1..8] {
            reader.verify(proof, None, &[]).unwrap();
        }
        reader
    };
    let mut overlap = pins.clone();
    overlap[0] = proofs[9].committee[3].public_key.clone();
    let mut changed = result;
    changed[0] ^= 1;
    for mut reader in [
        before_cut(10, result, pins.clone()),
        before_cut(9, changed, pins.clone()),
        before_cut(9, result, overlap),
        before_cut(9, result, public(&signers(151, 7))),
    ] {
        assert!(reader.verify(&proofs[8], None, &[]).is_err());
        assert_eq!(reader.authenticated_height(), Some(8));
        assert!(reader.tip_digest().is_none());
        assert!(reader.keys().is_empty());
        assert!(reader.require_taira_mldsa_execution().is_err());
    }
    let mut swapped = pins.clone();
    swapped.swap(0, 1);
    let mut selected = before_cut(9, result, pins);
    let mut reordered = before_cut(9, result, swapped);
    for reader in [&mut selected, &mut reordered] {
        reader.verify(&proofs[8], None, &[]).unwrap();
    }
    assert_ne!(selected.tip_digest(), reordered.tip_digest());
    let challenge = selected.challenge(&proofs[9], None).unwrap();
    assert!(
        reordered
            .verify(&proofs[9], None, &sign(&execution, challenge.message()))
            .is_err()
    );
    assert_eq!(reordered.authenticated_height(), Some(9));
}
