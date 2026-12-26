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
    // Signing refuses a key that does not bind the authority before it signs.
    assert_eq!(
        SignedSealedTransactionCommitment::try_sign(
            payload(AccountId::new(public_key.clone())),
            other.private_key(),
        ),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
    // The authority's own witness with another key's signature fails at the
    // signature.
    let signed_by_other = SignedSealedTransactionCommitment {
        signature: SignatureOf::new(
            other.private_key(),
            &payload(AccountId::new(public_key.clone())),
        ),
        payload: payload(AccountId::new(public_key.clone())),
        authority_key: single.authority_key.clone(),
    };
    assert!(matches!(
        signed_by_other.verify_signature(),
        Err(TransactionSignatureError::CryptoError(_))
    ));
    // The other key's own witness does not bind the authority.
    let rewitnessed = SignedSealedTransactionCommitment {
        authority_key: single_key_witness(other.public_key()).unwrap(),
        ..signed_by_other
    };
    assert_eq!(
        rewitnessed.authority_key(),
        Err(SignerKeyError::KeyMismatch)
    );
    assert_eq!(
        rewitnessed.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );

    let policy = MultisigPolicy::new(
        1,
        vec![
            crate::account::MultisigMember::new(public_key, 1).unwrap(),
            crate::account::MultisigMember::new(other.public_key().clone(), 1).unwrap(),
        ],
    )
    .unwrap();
    let multisig_payload = payload(AccountId::new_multisig(policy));
    assert_eq!(
        SignedSealedTransactionCommitment::try_sign(multisig_payload.clone(), &private_key),
        Err(TransactionSignatureError::AuthorityWitnessMismatch),
        "no single key binds a multisig authority"
    );
    let multisig = SignedSealedTransactionCommitment {
        signature: SignatureOf::new(&private_key, &multisig_payload),
        payload: multisig_payload,
        authority_key: single.authority_key.clone(),
    };
    assert_eq!(
        multisig.authority_key(),
        Err(SignerKeyError::NotSingleKey(AccountClass::Multisig))
    );
    assert!(matches!(
        multisig.verify_signature(),
        Err(TransactionSignatureError::UnsupportedMultisigAuthority)
    ));
}

/// 32 bytes inside Ed25519's structural envelope that decode to no key.
fn ed25519_non_point() -> [u8; 32] {
    (0_u8..=u8::MAX)
        .map(|byte| [byte; 32])
        .find(|bytes| {
            iroha_crypto::validate_public_key_structure(Algorithm::Ed25519, bytes).is_ok()
                && PublicKey::from_bytes(Algorithm::Ed25519, bytes).is_err()
        })
        .expect("some repeated byte is no Ed25519 point")
}

#[test]
fn sealed_commitment_verification_runs_in_section_5_6_order() {
    let key = iroha_crypto::KeyPair::from_seed(vec![0x5D; 32], Algorithm::Ed25519);
    let payload = |authority: AccountId| {
        SealedTransactionCommitmentPayload::new(
            test_network_id(0x5D),
            authority,
            Hash::prehashed([0x5D; Hash::LENGTH]),
            1,
            2,
            None,
        )
    };
    let signed = SignedSealedTransactionCommitment::sign(
        payload(AccountId::new(key.public_key().clone())),
        key.private_key(),
    );
    signed.verify_signature().unwrap();
    let with_witness = |authority_key: AuthorityWitness| SignedSealedTransactionCommitment {
        authority_key,
        ..signed.clone()
    };
    let (algorithm, own) = key.public_key().to_bytes();
    let member = crate::account::AuthorityWitnessMember::new(algorithm, own.to_vec(), 1);
    let policy_witness = AuthorityWitness::Multisig(crate::account::AuthorityWitnessPolicy::new(
        1,
        1,
        vec![member],
    ));

    // The class comes first: a multisig authority is refused whatever its
    // witness.
    let policy = MultisigPolicy::new(
        1,
        vec![crate::account::MultisigMember::new(key.public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let multisig = SignedSealedTransactionCommitment {
        payload: payload(AccountId::new_multisig(policy)),
        authority_key: policy_witness.clone(),
        ..signed.clone()
    };
    assert_eq!(
        multisig.verify_signature(),
        Err(TransactionSignatureError::UnsupportedMultisigAuthority)
    );
    // Then the variant: a single-key authority refuses a multisig witness.
    assert_eq!(
        with_witness(policy_witness).verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
    // Then the structure, before the binding: a 31-byte key binds nothing,
    // but is refused as malformed.
    assert!(matches!(
        with_witness(AuthorityWitness::single(algorithm, own[..31].to_vec())).verify_signature(),
        Err(TransactionSignatureError::MalformedAuthorityWitness(_))
    ));
    // Then the binding, before the decoding: a well-formed 32-byte value
    // that is no curve point is refused as a mismatch, not as malformed.
    let not_a_point = ed25519_non_point();
    assert_eq!(
        with_witness(AuthorityWitness::single(
            Algorithm::Ed25519,
            not_a_point.to_vec()
        ))
        .verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
}

#[test]
fn sealed_commitment_witness_is_in_the_wire_json_and_entrypoint_hash() {
    let key = iroha_crypto::KeyPair::from_seed(vec![0x5E; 32], Algorithm::Ed25519);
    let signed = SignedSealedTransactionCommitment::sign(
        SealedTransactionCommitmentPayload::new(
            test_network_id(0x5E),
            AccountId::new(key.public_key().clone()),
            Hash::prehashed([0x5E; Hash::LENGTH]),
            1,
            2,
            None,
        ),
        key.private_key(),
    );
    assert_eq!(
        signed.authority_key,
        single_key_witness(key.public_key()).unwrap()
    );
    let other = iroha_crypto::KeyPair::from_seed(vec![0x5F; 32], Algorithm::Ed25519);
    let rewitnessed = SignedSealedTransactionCommitment {
        authority_key: single_key_witness(other.public_key()).unwrap(),
        ..signed.clone()
    };
    assert_ne!(
        norito::codec::encode_adaptive(&signed),
        norito::codec::encode_adaptive(&rewitnessed)
    );
    assert_ne!(
        HashOf::new(&TransactionEntrypoint::SealedCommitment(signed.clone())),
        HashOf::new(&TransactionEntrypoint::SealedCommitment(rewitnessed)),
        "the entrypoint hash covers the witness"
    );
    let framed = norito::encode_canonical(&signed).expect("encode sealed commitment");
    assert_eq!(
        norito::decode_canonical::<SignedSealedTransactionCommitment>(&framed).unwrap(),
        signed
    );

    let json = norito::json::to_value(&signed).expect("serialize sealed commitment JSON");
    assert_eq!(
        norito::json::from_value::<SignedSealedTransactionCommitment>(json.clone())
            .expect("the JSON reads back"),
        signed
    );
    let mut without_witness = json;
    assert!(
        without_witness
            .as_object_mut()
            .expect("sealed commitment object")
            .remove("authority_key")
            .is_some(),
        "the JSON carries the witness"
    );
    assert!(
        norito::json::from_value::<SignedSealedTransactionCommitment>(without_witness).is_err(),
        "a sealed commitment without its witness must fail closed"
    );
}

fn sealed_payload(seed: u8, authority: AccountId) -> SealedTransactionCommitmentPayload {
    SealedTransactionCommitmentPayload::new(
        test_network_id(seed),
        authority,
        Hash::prehashed([seed; Hash::LENGTH]),
        1,
        2,
        None,
    )
}

#[test]
fn sealed_authority_key_errors_map_in_section_5_6_terms() {
    // A protocol authority is refused by its class before the binding, so the
    // mapping is pinned directly.
    assert_eq!(
        sealed_authority_key_error(SignerKeyError::NotSingleKey(AccountClass::Protocol)),
        TransactionSignatureError::ProtocolAuthority
    );
    assert_eq!(
        sealed_authority_key_error(SignerKeyError::NotSingleKey(AccountClass::Multisig)),
        TransactionSignatureError::UnsupportedMultisigAuthority
    );
    assert_eq!(
        sealed_authority_key_error(SignerKeyError::KeyMismatch),
        TransactionSignatureError::AuthorityWitnessMismatch
    );
    assert!(matches!(
        sealed_authority_key_error(SignerKeyError::MalformedKey),
        TransactionSignatureError::MalformedAuthorityWitness(_)
    ));
}

#[test]
fn no_truncated_sealed_frame_decodes_including_the_one_without_the_witness() {
    let key = iroha_crypto::KeyPair::from_seed(vec![0x60; 32], Algorithm::Ed25519);
    let signed = SignedSealedTransactionCommitment::sign(
        sealed_payload(0x60, AccountId::new(key.public_key().clone())),
        key.private_key(),
    );
    let bare = norito::codec::encode_adaptive(&signed);
    assert_eq!(
        norito::codec::decode_adaptive::<SignedSealedTransactionCommitment>(&bare).unwrap(),
        signed
    );
    // The witness is the last field, so one of these prefixes is exactly the
    // commitment without it.
    for cut in 0..bare.len() {
        assert!(
            norito::codec::decode_adaptive::<SignedSealedTransactionCommitment>(&bare[..cut])
                .is_err(),
            "a frame cut at byte {cut} decodes"
        );
    }
    let framed = norito::encode_canonical(&signed).expect("encode sealed commitment");
    for cut in 0..framed.len() {
        assert!(
            norito::decode_canonical::<SignedSealedTransactionCommitment>(&framed[..cut]).is_err(),
            "a canonical frame cut at byte {cut} decodes"
        );
    }
}

#[test]
#[should_panic(
    expected = "signing should succeed for a valid key pair and sealed commitment payload"
)]
fn sealed_commitment_sign_panics_on_a_key_that_does_not_bind() {
    let key = iroha_crypto::KeyPair::from_seed(vec![0x61; 32], Algorithm::Ed25519);
    let other = iroha_crypto::KeyPair::from_seed(vec![0x62; 32], Algorithm::Ed25519);
    let _unbound = SignedSealedTransactionCommitment::sign(
        sealed_payload(0x61, AccountId::new(key.public_key().clone())),
        other.private_key(),
    );
}

#[test]
fn sealed_carried_authority_key_yields_only_its_encoding() {
    let key = iroha_crypto::KeyPair::from_seed(vec![0x63; 32], Algorithm::Ed25519);
    let signed = SignedSealedTransactionCommitment::sign(
        sealed_payload(0x63, AccountId::new(key.public_key().clone())),
        key.private_key(),
    );
    let witness = single_key_witness(key.public_key()).unwrap();
    assert_eq!(
        signed.carried_authority_key(),
        CarriedAuthorityWitness::new(&witness)
    );
    assert_eq!(
        signed.carried_authority_key().encode(),
        norito::codec::encode_adaptive(&witness)
    );
    assert_eq!(
        signed.carried_authority_key().encoded_len().ok(),
        Some(norito::codec::encode_adaptive(&witness).len())
    );
}
#[test]
fn sealed_new_assembles_the_fields_and_a_foreign_key_is_a_key_mismatch() {
    let own = iroha_crypto::KeyPair::from_seed(vec![0x6A; 32], Algorithm::Ed25519);
    let foreign = iroha_crypto::KeyPair::from_seed(vec![0x6B; 32], Algorithm::Ed25519);
    let payload = sealed_payload(0x6A, AccountId::new(own.public_key().clone()));
    let signed = SignedSealedTransactionCommitment::sign(payload.clone(), own.private_key());
    let assembled = SignedSealedTransactionCommitment::new(
        signed.signature().clone(),
        payload.clone(),
        single_key_witness(own.public_key()).unwrap(),
    );
    assert_eq!(assembled, signed, "new reproduces the signed commitment");
    assembled.verify_signature().unwrap();

    // The input Core's `SignerKeyError::KeyMismatch` branch receives from series
    // step 2 on (section 9.4): a well-formed single key of another account, with
    // that key's valid signature. The accessor refuses it as a mismatch, not as a
    // malformed key, before any key is decoded or signature verified.
    let forged = SignedSealedTransactionCommitment::new(
        SignatureOf::new(foreign.private_key(), &payload),
        payload,
        single_key_witness(foreign.public_key()).unwrap(),
    );
    assert_eq!(forged.authority_key(), Err(SignerKeyError::KeyMismatch));
    assert_eq!(
        forged.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
}
