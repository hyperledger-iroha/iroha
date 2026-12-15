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
            2 | 3 => &first,
            4..=6 => &middle,
            7 => &last,
            _ => unreachable!(),
        };
        let transition = match height {
            3 => Some(public(&middle)),
            6 => Some(public(&last)),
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
        if height == 4 || height == 7 {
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
    assert_eq!(verifier.authenticated_height(), Some(7));
}
