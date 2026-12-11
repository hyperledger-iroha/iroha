//! Tests for sealed-transaction commitment signing and reveal binding.

use super::*;

#[test]
fn sealed_transaction_commitment_signs_and_reveals_expected_hash() {
    let tx = sample_signed_transaction();
    let private_key: iroha_crypto::PrivateKey =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .unwrap();
    let salt = [0xA5; 32];
    let reveal_deadline_height = 42;
    let network_id = tx.network_id().expect("ordinary transaction network id");
    let commitment =
        compute_sealed_transaction_commitment(network_id, &tx, salt, reveal_deadline_height);
    {
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        assert_eq!(
            compute_sealed_transaction_commitment(network_id, &tx, salt, reveal_deadline_height,),
            commitment
        );
    }
    let payload = SealedTransactionCommitmentPayload::new(
        *network_id,
        tx.authority().clone(),
        commitment,
        10,
        reveal_deadline_height,
        core::num::NonZeroU64::new(7),
    );
    let signed = SignedSealedTransactionCommitment::sign(payload.clone(), &private_key);
    signed
        .verify_signature()
        .expect("sealed commitment signature verifies");
    assert_eq!(signed.payload(), &payload);
    assert_eq!(signed.commitment(), &commitment);
    let reveal = SealedTransactionReveal::new(commitment, tx, salt);
    assert_eq!(
        reveal.expected_commitment_with_deadline(reveal_deadline_height),
        commitment
    );
    assert_ne!(
        reveal.expected_commitment_with_deadline(reveal_deadline_height + 1),
        commitment
    );
}
#[test]
fn sealed_transaction_commitment_try_sign_matches_compatibility_sign() {
    let tx = sample_signed_transaction();
    let private_key: iroha_crypto::PrivateKey =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .unwrap();
    let network_id = *tx.network_id().expect("ordinary transaction network id");
    let payload = SealedTransactionCommitmentPayload::new(
        network_id,
        tx.authority().clone(),
        compute_sealed_transaction_commitment(&network_id, &tx, [0x5A; 32], 64),
        11,
        64,
        core::num::NonZeroU64::new(9),
    );
    let fallible = SignedSealedTransactionCommitment::try_sign(payload.clone(), &private_key)
        .expect("sealed commitment signing should succeed");
    let compatibility = SignedSealedTransactionCommitment::sign(payload, &private_key);
    assert_eq!(fallible, compatibility);
    fallible
        .verify_signature()
        .expect("fallible sealed commitment signature verifies");
}
#[test]
fn sealed_transaction_commitment_authority_key_is_the_single_key_of_the_authority() {
    let private_key: iroha_crypto::PrivateKey =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .unwrap();
    let public_key = PublicKey::from(private_key.clone());
    let payload = |authority: AccountId| {
        SealedTransactionCommitmentPayload::new(
            test_network_id(0x5C),
            authority,
            Hash::prehashed([0x5C; Hash::LENGTH]),
            1,
            2,
            None,
        )
    };

    let single = SignedSealedTransactionCommitment::sign(
        payload(AccountId::new(public_key.clone())),
        &private_key,
    );
    let witness = single.authority_key().expect("single-key authority");
    let (algorithm, key_bytes) = public_key.to_bytes();
    assert_eq!(
        witness,
        AuthorityWitnessRef::Single {
            algorithm,
            key: key_bytes,
        }
    );
    assert!(witness.binds(single.authority()));
    assert_eq!(witness.single_public_key(), Ok(public_key.clone()));
    assert!(single.verify_signature().is_ok());

    let other = iroha_crypto::KeyPair::from_seed(vec![0x5C; 32], Algorithm::Ed25519);
    let signed_by_other = SignedSealedTransactionCommitment::sign(
        payload(AccountId::new(public_key.clone())),
        other.private_key(),
    );
    assert!(matches!(
        signed_by_other.verify_signature(),
        Err(TransactionSignatureError::CryptoError(_))
    ));

    let policy = MultisigPolicy::new(
        1,
        vec![
            crate::account::MultisigMember::new(public_key, 1).unwrap(),
            crate::account::MultisigMember::new(other.public_key().clone(), 1).unwrap(),
        ],
    )
    .unwrap();
    let multisig = SignedSealedTransactionCommitment::sign(
        payload(AccountId::new_multisig(policy)),
        &private_key,
    );
    assert_eq!(
        multisig.authority_key(),
        Err(SignerKeyError::NotSingleKey(AccountClass::Multisig))
    );
    assert!(matches!(
        multisig.verify_signature(),
        Err(TransactionSignatureError::UnsupportedMultisigAuthority)
    ));
}
