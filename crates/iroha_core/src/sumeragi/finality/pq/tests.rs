//! Original native State/Kura fixtures and private signing-state recovery.

use iroha_crypto::Hash;
use iroha_model_base::peer::PeerId;

use super::*;
use crate::{
    state::World,
    sumeragi::{
        finality::build_proof,
        test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    },
};

pub(super) fn fixture() -> CertifiedTestChain {
    CertifiedTestChain::start(TestChainConfig::new(World::default(), 10_000)).unwrap()
}

pub(super) fn identity(chain: &CertifiedTestChain, slot: usize) -> NodeIdentity {
    NodeIdentity {
        node_id: chain.validators()[slot].0.clone(),
        config_fingerprint: Hash::new(b"PQ signing test configuration"),
    }
}

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
}

pub(super) fn roster() -> Vec<KeyPair> {
    (1..=4).map(key).collect()
}

pub(super) fn initialized(chain: &CertifiedTestChain, keys: &[KeyPair]) -> SumeragiPqVerifierV1 {
    let view = chain.state().view();
    let proof = build_proof(&view, 1).unwrap();
    let mut verifier = SumeragiPqVerifierV1::new(
        chain.genesis(),
        chain.network_id(),
        view.chain_id().as_ref(),
        proof.committee.clone(),
        keys.iter().map(|key| key.public_key().clone()).collect(),
    )
    .unwrap();
    verifier.verify_genesis(&proof).unwrap();
    verifier
}

#[test]
fn suffix_receipt_uses_the_local_execution_decision_and_exact_height() {
    let mut chain = fixture();
    let genesis = initialized(&chain, &roster());
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    let view = chain.state().view();
    let height = NonZeroUsize::new(2).unwrap();
    let original = original_proof(&view, height, 2, &|| true).unwrap();
    let receipt = execution_proof(&view, height, 2, &|| true).unwrap();
    assert_eq!(receipt, original);
    assert_eq!(
        current_proof(&view, &genesis, height, 2, &|| true).unwrap(),
        original
    );
    assert!(genesis.challenge(&receipt, None).is_ok());
    assert!(execution_proof(&view, height, 3, &|| true).is_err());
    assert!(execution_proof(&view, NonZeroUsize::MIN, 1, &|| true).is_err());
    assert!(execution_proof(&view, height, 2, &|| false).is_err());
}

#[test]
fn local_quorum_matches_the_original_execution_and_refuses_regression_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let mut chain = fixture();
    let keys = roster();
    let genesis = initialized(&chain, &keys);
    let first_path = root.path().join("validator-0");
    let first = identity(&chain, 0);
    let first_signer =
        PqFinalitySignerV1::create(&first_path, chain.network_id(), &first, keys[0].clone())
            .unwrap();
    assert!(matches!(
        first_signer.sign(&chain.state().view(), &genesis, None),
        Err(PqSigningErrorV1::Source)
    ));
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    let view = chain.state().view();
    let proof = build_proof(&view, 2).unwrap();
    let challenge = genesis.challenge(&proof, None).unwrap();
    let mut votes = Vec::new();
    let mut signers = vec![first_signer];
    for (slot, key_pair) in keys.iter().enumerate().take(challenge.quorum()).skip(1) {
        signers.push(
            PqFinalitySignerV1::create(
                &root.path().join(format!("validator-{slot}")),
                chain.network_id(),
                &identity(&chain, slot),
                key_pair.clone(),
            )
            .unwrap(),
        );
    }
    for (expected_slot, signer) in signers.iter().enumerate() {
        let (local, slot, signature) = signer.sign(&view, &genesis, None).unwrap();
        assert_eq!(local, proof);
        assert_eq!(usize::from(slot), expected_slot);
        signature
            .verify(keys[expected_slot].public_key(), challenge.message())
            .unwrap();
        votes.push((slot, signature));
    }
    let mut verified = genesis.clone();
    verified.verify(&proof, None, &votes).unwrap();
    assert_eq!(verified.tip_digest(), Some(challenge.message()));
    drop(signers);

    let signer = PqFinalitySignerV1::open(&first_path, &first, keys[0].clone()).unwrap();
    let (_, slot, retry) = signer.sign(&view, &genesis, None).unwrap();
    assert_eq!(slot, 0);
    retry
        .verify(keys[0].public_key(), challenge.message())
        .unwrap();
    let mut changed = keys.clone();
    changed.swap(1, 2);
    let alternative = initialized(&chain, &changed);
    assert!(matches!(
        signer.sign(&view, &alternative, None),
        Err(PqSigningErrorV1::Conflict)
    ));
    let (next, _, _) = signer.sign(&view, &verified, None).unwrap();
    assert_eq!(next, build_proof(&view, 3).unwrap());
    assert!(matches!(
        signer.sign(&view, &genesis, None),
        Err(PqSigningErrorV1::Conflict)
    ));
}

#[test]
fn native_certificate_key_slot_and_epoch_must_all_match_before_reserving() {
    let root = tempfile::tempdir().unwrap();
    let mut chain = fixture();
    chain.commit(Vec::new());
    let keys = roster();
    let verifier = initialized(&chain, &keys);
    let signer = PqFinalitySignerV1::create(
        &root.path().join("local"),
        chain.network_id(),
        &identity(&chain, 0),
        keys[0].clone(),
    )
    .unwrap();
    let mut wrong_seat = keys.clone();
    wrong_seat.swap(0, 1);
    assert!(matches!(
        signer.sign(
            &chain.state().view(),
            &initialized(&chain, &wrong_seat),
            None
        ),
        Err(PqSigningErrorV1::Identity)
    ));
    assert!(matches!(
        signer.sign(&chain.state().view(), &verifier, Some(verifier.keys())),
        Err(PqSigningErrorV1::Finality(_))
    ));
    chain.corrupt_local_quorum_for_test(2, Signers::BelowQuorum);
    assert!(matches!(
        signer.sign(&chain.state().view(), &verifier, None),
        Err(PqSigningErrorV1::Native(_))
    ));
    assert!(RecordV1::read(&signer.directory).unwrap().last.is_none());
}

#[test]
fn reservation_survives_interruption_before_signing_and_rejects_a_different_slot_or_parent() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local");
    let mut chain = fixture();
    chain.commit(Vec::new());
    let keys = roster();
    let identity = identity(&chain, 0);
    let verifier = initialized(&chain, &keys);
    let view = chain.state().view();
    let proof = build_proof(&view, 2).unwrap();
    let challenge = verifier.challenge(&proof, None).unwrap();
    let owner =
        PqFinalitySignerV1::create(&path, chain.network_id(), &identity, keys[0].clone()).unwrap();
    let mut record = RecordV1::read(&owner.directory).unwrap();
    let vote = record.intent(&challenge).unwrap();
    let parent = verifier.tip_digest().unwrap();
    record.reserve(&owner.directory, vote, parent).unwrap();
    // Stop here, before the signing backend could have run.
    drop(owner);
    let reopened = PqFinalitySignerV1::open(&path, &identity, keys[0].clone()).unwrap();
    let mut recovered = RecordV1::read(&reopened.directory).unwrap();
    assert!(matches!(
        recovered.reserve(&reopened.directory, IntentV1 { slot: 1, ..vote }, parent),
        Err(PqSigningErrorV1::Conflict)
    ));
    assert!(matches!(
        recovered.reserve(&reopened.directory, IntentV1 { height: 3, ..vote }, parent),
        Err(PqSigningErrorV1::Conflict)
    ));
    let (_, _, signature) = reopened.sign(&view, &verifier, None).unwrap();
    signature
        .verify(keys[0].public_key(), challenge.message())
        .unwrap();
}

#[test]
fn existing_ownership_and_missing_or_damaged_state_never_reinitialize() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local");
    let chain = fixture();
    let local = identity(&chain, 0);
    let key_pair = key(9);
    let reopen = || PqFinalitySignerV1::open(&path, &local, key_pair.clone());
    let provision =
        || PqFinalitySignerV1::create(&path, chain.network_id(), &local, key_pair.clone());
    assert!(reopen().is_err());
    assert!(matches!(
        PqFinalitySignerV1::create(
            &path,
            chain.network_id(),
            &local,
            KeyPair::from_seed(vec![8; 32], Algorithm::Ed25519),
        ),
        Err(PqSigningErrorV1::Identity)
    ));
    let wrong_identity = NodeIdentity {
        node_id: PeerId::new(key_pair.public_key().clone()),
        config_fingerprint: local.config_fingerprint,
    };
    assert!(matches!(
        PqFinalitySignerV1::create(&path, chain.network_id(), &wrong_identity, key_pair.clone()),
        Err(PqSigningErrorV1::Identity)
    ));
    let owner = provision().unwrap();
    assert!(reopen().is_err());
    assert!(provision().is_err());
    drop(owner);
    assert!(matches!(
        PqFinalitySignerV1::open(&path, &identity(&chain, 1), key_pair.clone()),
        Err(PqSigningErrorV1::Identity)
    ));
    assert!(matches!(
        PqFinalitySignerV1::open(&path, &local, key(10)),
        Err(PqSigningErrorV1::Identity)
    ));
    let owner = reopen().unwrap();
    owner
        .directory
        .write_atomic(STATE, b"truncated", PublishMode::Replace)
        .unwrap();
    assert!(owner.recheck(&owner.record.lock().unwrap()).is_err());
    drop(owner);
    assert!(matches!(reopen(), Err(PqSigningErrorV1::Record)));
    let directory = PrivateDirectory::open(&path).unwrap();
    directory.remove_private(STATE).unwrap();
    assert!(reopen().is_err());
    assert!(provision().is_err());
}
