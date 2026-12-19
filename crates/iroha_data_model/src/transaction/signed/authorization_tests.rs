//! Authorization-envelope and multisignature transaction tests.

use super::{
    AuthorizingKeys, BoundAuthorityWitness, EntrypointHashMemo, Executable, FeePaymentIntent,
    MultisigSignature, MultisigSignatures, ReferencedKeys, SignedTransaction, TransactionBuilder,
    TransactionDomain, TransactionSignature, TransactionSignatureError, model, test_network_id,
};
use crate::{
    Level,
    account::{
        AccountController, AccountId, AuthorityWitness, AuthorityWitnessMember,
        AuthorityWitnessPolicy, MultisigMember, MultisigPolicy, WitnessKeyError,
    },
    prelude::Log,
};
use iroha_crypto::{Algorithm, KeyPair, PrivateKey, PublicKey, SignatureOf};
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_primitives::const_vec::ConstVec;

fn checked_transaction_payload_signature(
    private_key: &PrivateKey,
    payload: &model::TransactionPayload,
) -> SignatureOf<model::TransactionPayload> {
    SignatureOf::try_new(private_key, payload).expect("checked transaction fixture signature")
}

fn checked_random_keypair() -> KeyPair {
    KeyPair::try_random().expect("test fixture random key generation should succeed")
}

fn checked_random_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm).unwrap_or_else(|error| {
        panic!("{algorithm:?} transaction fixture key generation should succeed: {error}")
    })
}

fn sample_signed_transaction() -> SignedTransaction {
    sample_signed_transaction_for(&checked_random_keypair())
}

fn sample_signed_transaction_for(keypair: &KeyPair) -> SignedTransaction {
    TransactionBuilder::new(
        test_network_id(0x2E),
        AccountId::new(keypair.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "authorization envelope".into())])
    .sign(keypair.private_key())
}

fn key_witness(key: &PublicKey) -> AuthorityWitness {
    super::single_key_witness(key).expect("an exposed key")
}

fn policy_witness(policy: &MultisigPolicy) -> AuthorityWitness {
    AuthorityWitness::try_from_controller(&AccountController::Multisig(policy.clone()))
        .expect("a validated policy")
}

fn empty_multisig_payload(network: u8, policy: MultisigPolicy) -> model::TransactionPayload {
    let _domain: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    model::TransactionPayload {
        domain: TransactionDomain::Network(test_network_id(network)),
        authority: AccountId::new_multisig(policy),
        creation_time_ms: 0,
        instructions: Executable::Instructions(ConstVec::from(Vec::new())),
        time_to_live_ms: None,
        nonce: None,
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),

        metadata: Metadata::default(),
        attachments: None,
    }
}

#[test]
fn verify_signature_rejects_missing_multisig_signatures() {
    let signer = checked_random_keypair();
    let member =
        MultisigMember::new(signer.public_key().clone(), 1).expect("multisig member valid");
    let policy = MultisigPolicy::new(1, vec![member]).expect("multisig policy valid");
    let authority_witness = policy_witness(&policy);
    let payload = empty_multisig_payload(0x20, policy);
    let signature = TransactionSignature(checked_transaction_payload_signature(
        signer.private_key(),
        &payload,
    ));
    let tx = SignedTransaction {
        signature,
        payload,
        multisig_signatures: None,
        authority_witness,
        entrypoint_hash: EntrypointHashMemo::default(),
    };
    let err = tx
        .verify_signature()
        .expect_err("multisig must be rejected");
    assert!(
        matches!(err, TransactionSignatureError::MissingMultisigSignatures),
        "expected MissingMultisigSignatures, got {err:?}"
    );
    assert_eq!(
        err.to_string(),
        "missing multisig signatures for multisig authority",
        "expected stable multisig missing-signatures reason"
    );
}
#[test]
fn verify_signature_accepts_multisig_with_quorum() {
    let signer = checked_random_keypair();
    let member =
        MultisigMember::new(signer.public_key().clone(), 2).expect("multisig member valid");
    let policy = MultisigPolicy::new(2, vec![member]).expect("multisig policy valid");
    let authority_witness = policy_witness(&policy);
    let payload = empty_multisig_payload(0x21, policy);
    let member_sig = checked_transaction_payload_signature(signer.private_key(), &payload);
    let signature = TransactionSignature(member_sig.clone());
    let multisig_signatures = MultisigSignatures::new(vec![MultisigSignature::new(0, member_sig)]);
    let tx = SignedTransaction {
        signature,
        payload,
        multisig_signatures: Some(multisig_signatures),
        authority_witness,
        entrypoint_hash: EntrypointHashMemo::default(),
    };
    tx.verify_signature()
        .expect("multisig with quorum must verify");
    let mut noncanonical = tx;
    let unrelated = checked_random_keypair();
    noncanonical.signature = TransactionSignature(checked_transaction_payload_signature(
        unrelated.private_key(),
        noncanonical.payload(),
    ));
    assert_eq!(
        noncanonical
            .verify_signature()
            .expect_err("the primary signature must duplicate the first canonical bundle item"),
        TransactionSignatureError::NonCanonicalMultisigSignatures
    );
}

#[test]
fn signed_transaction_json_rejects_unknown_authorization_envelope_fields() {
    let mut single = norito::json::to_value(&sample_signed_transaction())
        .expect("serialize signed transaction JSON");
    single
        .as_object_mut()
        .expect("signed transaction envelope")
        .insert("legacy".to_owned(), norito::json::Value::Null);
    assert!(
        norito::json::from_value::<SignedTransaction>(single).is_err(),
        "unknown signed-transaction field must fail closed"
    );

    let signer = checked_random_keypair();
    let member =
        MultisigMember::new(signer.public_key().clone(), 1).expect("multisig member valid");
    let policy = MultisigPolicy::new(1, vec![member]).expect("multisig policy valid");
    let authority_witness = policy_witness(&policy);
    let payload = empty_multisig_payload(0x2F, policy);
    let member_signature = checked_transaction_payload_signature(signer.private_key(), &payload);
    let transaction = SignedTransaction {
        signature: TransactionSignature(member_signature.clone()),
        payload,
        multisig_signatures: Some(MultisigSignatures::new(vec![MultisigSignature::new(
            0,
            member_signature,
        )])),
        authority_witness,
        entrypoint_hash: EntrypointHashMemo::default(),
    };
    let canonical =
        norito::json::to_value(&transaction).expect("serialize multisig transaction JSON");
    assert_eq!(
        norito::json::from_value::<SignedTransaction>(canonical.clone())
            .expect("the canonical JSON reads back"),
        transaction,
        "the witness and the member indices round-trip through JSON"
    );
    let mut without_witness = canonical.clone();
    assert!(
        without_witness
            .as_object_mut()
            .expect("signed transaction envelope")
            .remove("authority_witness")
            .is_some(),
        "the envelope carries the witness"
    );
    assert!(
        norito::json::from_value::<SignedTransaction>(without_witness).is_err(),
        "a signed transaction without its witness must fail closed"
    );

    let mut bundle = canonical.clone();
    bundle
        .get_mut("multisig_signatures")
        .and_then(norito::json::Value::as_object_mut)
        .expect("multisig bundle envelope")
        .insert("legacy".to_owned(), norito::json::Value::Null);
    assert!(
        norito::json::from_value::<SignedTransaction>(bundle).is_err(),
        "unknown multisig bundle field must fail closed"
    );

    // The witness refuses unknown fields at every level as well: its
    // envelope, a single key's envelope, the policy and each member.
    let mut single_witness = norito::json::to_value(&sample_signed_transaction())
        .expect("serialize signed transaction JSON");
    single_witness
        .get_mut("authority_witness")
        .and_then(norito::json::Value::as_object_mut)
        .expect("single-key witness envelope")
        .insert("legacy".to_owned(), norito::json::Value::Null);
    assert!(
        norito::json::from_value::<SignedTransaction>(single_witness).is_err(),
        "unknown single-key witness field must fail closed"
    );
    let mut witness_envelope = canonical.clone();
    witness_envelope
        .get_mut("authority_witness")
        .and_then(norito::json::Value::as_object_mut)
        .expect("multisig witness envelope")
        .insert("legacy".to_owned(), norito::json::Value::Null);
    assert!(
        norito::json::from_value::<SignedTransaction>(witness_envelope).is_err(),
        "unknown multisig witness field must fail closed"
    );
    let mut witness_policy = canonical.clone();
    witness_policy
        .get_mut("authority_witness")
        .and_then(|witness| witness.get_mut("payload"))
        .and_then(norito::json::Value::as_object_mut)
        .expect("witness policy")
        .insert("legacy".to_owned(), norito::json::Value::Null);
    assert!(
        norito::json::from_value::<SignedTransaction>(witness_policy).is_err(),
        "unknown witness policy field must fail closed"
    );
    let mut witness_member = canonical.clone();
    witness_member
        .get_mut("authority_witness")
        .and_then(|witness| witness.get_mut("payload"))
        .and_then(|policy| policy.get_mut("members"))
        .and_then(norito::json::Value::as_array_mut)
        .and_then(|members| members.first_mut())
        .and_then(norito::json::Value::as_object_mut)
        .expect("witness member")
        .insert("legacy".to_owned(), norito::json::Value::Null);
    assert!(
        norito::json::from_value::<SignedTransaction>(witness_member).is_err(),
        "unknown witness member field must fail closed"
    );

    let mut entry = canonical;
    entry
        .get_mut("multisig_signatures")
        .and_then(|bundle| bundle.get_mut("signatures"))
        .and_then(norito::json::Value::as_array_mut)
        .and_then(|signatures| signatures.first_mut())
        .and_then(norito::json::Value::as_object_mut)
        .expect("multisig signature envelope")
        .insert("legacy".to_owned(), norito::json::Value::Null);
    assert!(
        norito::json::from_value::<SignedTransaction>(entry).is_err(),
        "unknown multisig signature field must fail closed"
    );
}
#[test]
fn verify_signature_rejects_multisig_bundle_for_single_controller() {
    let chain = test_network_id(0x22);
    let _domain: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let keypair = checked_random_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let mut tx = TransactionBuilder::new(
        chain,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "single authority".into())])
    .sign(keypair.private_key());
    // A proof bundle for a different controller shape must not create an
    // alternate accepted envelope for the same signed intent.
    let payload = tx.payload().clone();
    let extraneous_signer = checked_random_keypair();
    let stray_signature =
        checked_transaction_payload_signature(extraneous_signer.private_key(), &payload);
    tx.set_multisig_signatures(MultisigSignatures::new(vec![MultisigSignature::new(
        0,
        stray_signature,
    )]));
    assert_eq!(
        tx.signature_count(),
        1,
        "single controller counts only its own signature"
    );
    assert_eq!(
        tx.verify_signature()
            .expect_err("single authority must reject multisig proof data"),
        TransactionSignatureError::UnexpectedMultisigSignatures
    );
}
#[test]
fn transaction_builder_try_sign_multisig_with_policy_rejects_empty_signers() {
    let chain = test_network_id(0x23);
    let signer = checked_random_keypair();
    let member =
        MultisigMember::new(signer.public_key().clone(), 1).expect("multisig member valid");
    let policy = MultisigPolicy::new(1, vec![member]).expect("multisig policy valid");
    let authority = AccountId::new_multisig(policy.clone());
    let builder = TransactionBuilder::new(
        chain,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "empty multisig".into())]);
    let err = builder
        .try_sign_multisig_with_policy(&policy, core::iter::empty::<&iroha_crypto::PrivateKey>())
        .expect_err("empty signer set must be rejected");
    assert!(matches!(err, TransactionSignatureError::NoSignatures));
}
#[test]
fn verify_signature_rejects_empty_multisig_bundle() {
    let signer = checked_random_keypair();
    let member =
        MultisigMember::new(signer.public_key().clone(), 1).expect("multisig member valid");
    let policy = MultisigPolicy::new(1, vec![member]).expect("multisig policy valid");
    let authority_witness = policy_witness(&policy);
    let payload = empty_multisig_payload(0x24, policy);
    let signature = TransactionSignature(checked_transaction_payload_signature(
        signer.private_key(),
        &payload,
    ));
    let tx = SignedTransaction {
        signature,
        payload,
        multisig_signatures: Some(MultisigSignatures::new(Vec::new())),
        authority_witness,
        entrypoint_hash: EntrypointHashMemo::default(),
    };
    let err = tx
        .verify_signature()
        .expect_err("empty multisig bundle must fail");
    assert!(
        matches!(err, TransactionSignatureError::NoSignatures),
        "expected NoSignatures, got {err:?}"
    );
}
#[test]
fn verify_signature_rejects_unknown_signer() {
    let member_key = checked_random_keypair();
    let unknown_key = checked_random_keypair();
    let member =
        MultisigMember::new(member_key.public_key().clone(), 1).expect("multisig member valid");
    let policy = MultisigPolicy::new(1, vec![member]).expect("multisig policy valid");
    let authority_witness = policy_witness(&policy);
    let payload = empty_multisig_payload(0x25, policy);
    let unknown_signature =
        checked_transaction_payload_signature(unknown_key.private_key(), &payload);
    let signature = TransactionSignature(unknown_signature.clone());
    // Index 1 is past the one-member policy's end.
    let multisig_signatures =
        MultisigSignatures::new(vec![MultisigSignature::new(1, unknown_signature)]);
    let tx = SignedTransaction {
        signature,
        payload,
        multisig_signatures: Some(multisig_signatures),
        authority_witness,
        entrypoint_hash: EntrypointHashMemo::default(),
    };
    let err = tx
        .verify_signature()
        .expect_err("unknown signer must be rejected");
    assert!(
        matches!(err, TransactionSignatureError::UnknownMultisigSigner),
        "expected UnknownMultisigSigner, got {err:?}"
    );
}
#[test]
fn verify_signature_does_not_double_count_duplicates() {
    let signer = checked_random_keypair();
    let other = checked_random_keypair();
    let members = vec![
        MultisigMember::new(signer.public_key().clone(), 1).expect("multisig member valid"),
        MultisigMember::new(other.public_key().clone(), 1).expect("multisig member valid"),
    ];
    let policy = MultisigPolicy::new(2, members).expect("multisig policy valid");
    let member = u16::try_from(policy.member_index(signer.public_key()).unwrap()).unwrap();
    let authority_witness = policy_witness(&policy);
    let payload = empty_multisig_payload(0x26, policy);
    let signature = TransactionSignature(checked_transaction_payload_signature(
        signer.private_key(),
        &payload,
    ));
    let duplicate_signature = checked_transaction_payload_signature(signer.private_key(), &payload);
    let multisig_signatures = MultisigSignatures::new(vec![
        MultisigSignature::new(member, duplicate_signature.clone()),
        MultisigSignature::new(member, duplicate_signature),
    ]);
    let tx = SignedTransaction {
        signature,
        payload,
        multisig_signatures: Some(multisig_signatures),
        authority_witness,
        entrypoint_hash: EntrypointHashMemo::default(),
    };
    assert_eq!(
        tx.verify_signature()
            .expect_err("duplicate signatures are a non-canonical proof"),
        TransactionSignatureError::NonCanonicalMultisigSignatures
    );
}
#[test]
fn verify_signature_accepts_mixed_algorithms() {
    let chain = test_network_id(0x27);
    let _domain: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let ed = checked_random_keypair();
    let secp = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
    let members = vec![
        MultisigMember::new(ed.public_key().clone(), 1).expect("member"),
        MultisigMember::new(secp.public_key().clone(), 1).expect("member"),
    ];
    let policy = MultisigPolicy::new(2, members).expect("policy");
    let authority = AccountId::new_multisig(policy.clone());
    let tx = TransactionBuilder::new(
        chain,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .sign_multisig_with_policy(&policy, vec![ed.private_key(), secp.private_key()]);
    assert_eq!(tx.signature_count(), 2);
    tx.verify_signature()
        .expect("mixed-algorithm multisig should verify");
}

#[test]
fn multisig_bundle_matches_individual_payload_signatures_and_weights() {
    let ed = checked_random_keypair_with_algorithm(Algorithm::Ed25519);
    let secp = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
    let policy = MultisigPolicy::new(
        5,
        vec![
            MultisigMember::new(ed.public_key().clone(), 2).unwrap(),
            MultisigMember::new(secp.public_key().clone(), 3).unwrap(),
        ],
    )
    .unwrap();
    let builder = TransactionBuilder::new(
        test_network_id(0x29),
        AccountId::new_multisig(policy.clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "shared payload".into())]);
    let expected = MultisigSignatures::new(
        [&secp, &ed]
            .map(|key| {
                MultisigSignature::new(
                    u16::try_from(policy.member_index(key.public_key()).unwrap()).unwrap(),
                    checked_transaction_payload_signature(key.private_key(), builder.payload()),
                )
            })
            .into(),
    );
    let partial = builder
        .clone()
        .try_sign_multisig_with_policy(&policy, [secp.private_key()])
        .unwrap();
    assert_eq!(
        partial.verify_signature(),
        Err(TransactionSignatureError::InsufficientMultisigWeight {
            collected: 3,
            required: 5,
        })
    );
    let partially_signed = builder
        .clone()
        .with_multisig_signatures(partial.multisig_signatures().unwrap().clone());
    assert_eq!(
        partially_signed
            .clone()
            .try_sign_multisig_with_policy(&policy, [secp.private_key()]),
        Err(TransactionSignatureError::NonCanonicalMultisigSignatures)
    );
    let completed = partially_signed
        .try_sign_multisig_with_policy(&policy, [ed.private_key()])
        .unwrap();
    assert_eq!(completed.multisig_signatures(), Some(&expected));
    completed.verify_signature().unwrap();

    let complete = builder
        .try_sign_multisig_with_policy(&policy, [secp.private_key(), ed.private_key()])
        .unwrap();
    assert_eq!(complete.multisig_signatures(), Some(&expected));
    complete.verify_signature().unwrap();
}

#[test]
fn multisig_reports_the_first_invalid_witness_even_after_quorum() {
    let keys = [
        checked_random_keypair(),
        checked_random_keypair(),
        checked_random_keypair(),
    ];
    let policy = MultisigPolicy::new(
        1,
        keys[..2]
            .iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let builder = TransactionBuilder::new(
        test_network_id(0x2A),
        AccountId::new_multisig(policy.clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    // A key outside the policy has no member index, so it cannot sign.
    assert_eq!(
        builder
            .clone()
            .try_sign_multisig_with_policy(&policy, keys.iter().map(KeyPair::private_key)),
        Err(TransactionSignatureError::UnknownMultisigSigner)
    );
    let mut transaction = builder
        .try_sign_multisig_with_policy(&policy, keys[..2].iter().map(KeyPair::private_key))
        .unwrap();
    transaction.verify_signature().unwrap();
    // An index past the member list is refused before any key is decoded or
    // any signature verified (section 5.4), even with a valid signature.
    let stranger_signature =
        checked_transaction_payload_signature(keys[2].private_key(), transaction.payload());
    let bundle = transaction.multisig_signatures.as_mut().unwrap();
    bundle
        .signatures
        .push(MultisigSignature::new(2, stranger_signature));
    assert_eq!(
        transaction.verify_signature(),
        Err(TransactionSignatureError::UnknownMultisigSigner)
    );
    // The first member already meets quorum. Its signature cannot authorize
    // the second member, and the bundle checks still precede that error.
    transaction.multisig_signatures.as_mut().unwrap().signatures[1].signature =
        transaction.signature.0.clone();
    assert_eq!(
        transaction.verify_signature(),
        Err(TransactionSignatureError::UnknownMultisigSigner)
    );
    transaction
        .multisig_signatures
        .as_mut()
        .unwrap()
        .signatures
        .pop();
    assert!(matches!(
        transaction.verify_signature(),
        Err(TransactionSignatureError::CryptoError(_))
    ));
}
#[test]
fn signature_count_tracks_all_multisig_entries() {
    let signer = checked_random_keypair();
    let member =
        MultisigMember::new(signer.public_key().clone(), 1).expect("multisig member valid");
    let policy = MultisigPolicy::new(1, vec![member]).expect("multisig policy valid");
    let authority_witness = policy_witness(&policy);
    let payload = empty_multisig_payload(0x28, policy);
    let signature = checked_transaction_payload_signature(signer.private_key(), &payload);
    let multisig_signatures = MultisigSignatures::new(vec![
        MultisigSignature::new(0, signature.clone()),
        MultisigSignature::new(0, signature.clone()),
        MultisigSignature::new(0, signature.clone()),
    ]);
    let tx = SignedTransaction {
        signature: TransactionSignature(signature),
        payload,
        multisig_signatures: Some(multisig_signatures),
        authority_witness,
        entrypoint_hash: EntrypointHashMemo::default(),
    };
    assert_eq!(tx.signature_count(), 3);
    assert_eq!(
        tx.verify_signature()
            .expect_err("duplicate multisig entries must fail closed"),
        TransactionSignatureError::NonCanonicalMultisigSignatures
    );
}

#[test]
fn signed_transaction_verification_borrows_original_signature_under_decode_refusal() {
    for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa] {
        let signer = checked_random_keypair_with_algorithm(algorithm);
        let other = checked_random_keypair_with_algorithm(algorithm);
        let transaction = TransactionBuilder::new(
            test_network_id(0x69),
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "original signature".into())])
        .sign(signer.private_key());
        let mut forged = transaction.clone();
        forged.signature = TransactionSignature(checked_transaction_payload_signature(
            other.private_key(),
            forged.payload(),
        ));
        let original_signature = transaction.signature.0.payload().to_vec();
        transaction.verify_signature().unwrap();
        assert!(forged.verify_signature().is_err());
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
        norito::with_decode_limits_scope(limits, || {
            transaction
                .verify_signature()
                .expect("borrowed valid relation");
            assert!(
                forged.verify_signature().is_err(),
                "forged relation remains rejected"
            );
        });
        assert_eq!(transaction.signature.0.payload(), original_signature);
        transaction.verify_signature().unwrap();
    }
}

fn multisig_builder(network: u8, policy: MultisigPolicy) -> TransactionBuilder {
    TransactionBuilder::new(
        test_network_id(network),
        AccountId::new_multisig(policy),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "policy-bound multisig".into())])
}

#[test]
fn try_sign_multisig_with_policy_checks_the_authority_policy() {
    let signers = [checked_random_keypair(), checked_random_keypair()];
    let members: Vec<MultisigMember> = signers
        .iter()
        .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
        .collect();
    let policy = MultisigPolicy::new(2, members.clone()).unwrap();
    let other_policy = MultisigPolicy::new(1, members).unwrap();
    let private_keys = signers.each_ref().map(KeyPair::private_key);

    let builder = multisig_builder(0x6A, policy.clone());
    let signed = builder
        .clone()
        .try_sign_multisig_with_policy(&policy, private_keys)
        .expect("the authority's own policy signs");
    signed.verify_signature().unwrap();
    assert_eq!(
        signed.bound_authority_witness().unwrap().view(),
        policy_witness(&policy).view()
    );
    // Signatures are randomized, so the transactions agree in everything the
    // signers sign, in the witness and in who signed, in bundle order.
    let signers_of = |transaction: &SignedTransaction| -> Vec<u16> {
        transaction
            .multisig_signatures()
            .expect("multisig bundle")
            .signatures
            .iter()
            .map(|entry| entry.member)
            .collect()
    };
    let panicking = builder
        .clone()
        .sign_multisig_with_policy(&policy, private_keys);
    for other in [&panicking] {
        other.verify_signature().unwrap();
        assert_eq!(
            other.payload(),
            signed.payload(),
            "the policy check adds nothing to the signed payload"
        );
        assert_eq!(other.authority_witness, signed.authority_witness);
        assert_eq!(signers_of(other), signers_of(&signed));
    }
    assert_eq!(
        builder
            .clone()
            .try_sign_multisig_with_policy(&other_policy, private_keys),
        Err(TransactionSignatureError::AuthorityPolicyMismatch)
    );
    let single_authority = TransactionBuilder::new(
        test_network_id(0x6A),
        AccountId::new(signers[0].public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    assert_eq!(
        single_authority
            .clone()
            .try_sign_multisig_with_policy(&policy, private_keys),
        Err(TransactionSignatureError::AuthorityPolicyMismatch)
    );
    assert_eq!(
        builder.try_sign_multisig_with_policy(&policy, core::iter::empty::<&PrivateKey>()),
        Err(TransactionSignatureError::NoSignatures)
    );
    assert_eq!(
        TransactionSignatureError::AuthorityPolicyMismatch.to_string(),
        "transaction authority is not controlled by the supplied multisig policy"
    );
}

/// `specs/account_id_commitment.md` section 4: the multisig signing forms
/// take the policy, name each signer by its member index and refuse at
/// construction a key outside the policy or a policy that does not control the
/// authority. `sign_multisig_with_policy` panics at the same points.
#[test]
fn multisig_signing_with_the_policy_refuses_at_construction() {
    let member = checked_random_keypair();
    let stranger = checked_random_keypair();
    let policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(member.public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let builder = multisig_builder(0x6C, policy.clone());
    assert_eq!(
        builder
            .clone()
            .try_sign_multisig_with_policy(&policy, [stranger.private_key()]),
        Err(TransactionSignatureError::UnknownMultisigSigner),
        "a key outside the policy names no member"
    );
    assert_eq!(
        builder
            .clone()
            .try_sign_multisig_with_policy(&policy, [member.private_key(), stranger.private_key()]),
        Err(TransactionSignatureError::UnknownMultisigSigner),
        "one stranger refuses the whole bundle"
    );
    let single = TransactionBuilder::new(
        test_network_id(0x6C),
        AccountId::new(member.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "single-key authority".into())]);
    assert_eq!(
        single
            .clone()
            .try_sign_multisig_with_policy(&policy, [member.private_key()]),
        Err(TransactionSignatureError::AuthorityPolicyMismatch),
        "no policy controls a single-key authority"
    );
    for (refused, signers) in [
        (builder.clone(), [stranger.private_key()]),
        (single, [member.private_key()]),
    ] {
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                refused.sign_multisig_with_policy(&policy, signers)
            }))
            .is_err(),
            "sign_multisig_with_policy panics where try_sign_multisig_with_policy refuses"
        );
    }
    let signed = builder.sign_multisig_with_policy(&policy, [member.private_key()]);
    signed.verify_signature().unwrap();
    assert_eq!(
        signed
            .multisig_signatures()
            .expect("multisig bundle")
            .signatures
            .iter()
            .map(|entry| entry.member)
            .collect::<Vec<_>>(),
        [0]
    );
}

/// `specs/account_id_commitment.md` sections 5.1 and 6.2 (Musubi compact
/// release envelope): the carried-witness builder binds the witness and runs
/// the bundle checks as admission does, and builds what the key- and
/// policy-taking builders build.
///
#[test]
fn try_build_with_carried_witness_binds_as_admission_binds() {
    let witness_of = |key: &KeyPair| {
        AuthorityWitness::try_from_controller(&AccountController::Single(key.public_key().clone()))
            .unwrap()
    };
    // A single-key authority.
    let key = checked_random_keypair();
    let other = checked_random_keypair();
    let single = TransactionBuilder::new(
        test_network_id(0x6D),
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "carried witness".into())]);
    let signature = checked_transaction_payload_signature(key.private_key(), single.payload());
    let primary = || iroha_crypto::Signature::from(signature.clone());
    let built = single
        .clone()
        .try_build_with_carried_witness(primary(), witness_of(&key))
        .expect("the authority's own key builds");
    built.verify_signature().unwrap();
    assert_eq!(
        built,
        single
            .clone()
            .try_build_with_signature(primary(), key.public_key())
            .unwrap()
    );
    let members: Vec<MultisigMember> = [&key, &other]
        .iter()
        .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
        .collect();
    let policy = MultisigPolicy::new(1, members).unwrap();
    for (witness, error) in [
        (
            witness_of(&other),
            TransactionSignatureError::AuthorityWitnessMismatch,
        ),
        (
            policy_witness(&policy),
            TransactionSignatureError::AuthorityWitnessMismatch,
        ),
    ] {
        assert_eq!(
            single
                .clone()
                .try_build_with_carried_witness(primary(), witness),
            Err(error)
        );
    }
    assert_eq!(
        single
            .clone()
            .with_multisig_signatures(MultisigSignatures::new(vec![MultisigSignature::new(
                0,
                signature.clone(),
            )]))
            .try_build_with_carried_witness(primary(), witness_of(&key)),
        Err(TransactionSignatureError::UnexpectedMultisigSignatures)
    );

    // A multisig authority.
    let builder = multisig_builder(0x6E, policy.clone());
    let entry = |member: u16| {
        let signer = [&key, &other]
            .into_iter()
            .find(|signer| policy.member_index(signer.public_key()) == Some(usize::from(member)))
            .expect("a member");
        MultisigSignature::new(
            member,
            checked_transaction_payload_signature(signer.private_key(), builder.payload()),
        )
    };
    let primary_of =
        |entry: &MultisigSignature| iroha_crypto::Signature::from(entry.signature.clone());
    let bundle = MultisigSignatures::new(vec![entry(0), entry(1)]);
    let built = builder
        .clone()
        .with_multisig_signatures(bundle.clone())
        .try_build_with_carried_witness(primary_of(&bundle.signatures[0]), policy_witness(&policy))
        .expect("the authority's own policy and bundle build");
    built.verify_signature().unwrap();
    assert_eq!(
        built,
        builder
            .clone()
            .try_build_with_multisig_signatures(&policy, bundle.clone())
            .unwrap()
    );
    let other_policy = MultisigPolicy::new(
        2,
        vec![
            MultisigMember::new(key.public_key().clone(), 1).unwrap(),
            MultisigMember::new(other.public_key().clone(), 1).unwrap(),
        ],
    )
    .unwrap();
    for (bundle, primary, witness, error) in [
        (
            Some(bundle.clone()),
            primary_of(&bundle.signatures[0]),
            policy_witness(&other_policy),
            TransactionSignatureError::AuthorityWitnessMismatch,
        ),
        (
            Some(bundle.clone()),
            primary_of(&bundle.signatures[0]),
            witness_of(&key),
            TransactionSignatureError::AuthorityWitnessMismatch,
        ),
        (
            None,
            primary_of(&bundle.signatures[0]),
            policy_witness(&policy),
            TransactionSignatureError::MissingMultisigSignatures,
        ),
        (
            Some(MultisigSignatures::new(Vec::new())),
            primary_of(&bundle.signatures[0]),
            policy_witness(&policy),
            TransactionSignatureError::NoSignatures,
        ),
        (
            Some(MultisigSignatures::new(vec![entry(0), entry(0)])),
            primary_of(&bundle.signatures[0]),
            policy_witness(&policy),
            TransactionSignatureError::NonCanonicalMultisigSignatures,
        ),
        (
            Some(bundle.clone()),
            primary_of(&bundle.signatures[1]),
            policy_witness(&policy),
            TransactionSignatureError::NonCanonicalMultisigSignatures,
        ),
        (
            // The bundle's own first entry: the default algorithm (ML-DSA)
            // signs with fresh randomness, so `entry(0)` would sign anew and
            // no longer match the primary signature.
            Some(MultisigSignatures::new(vec![
                bundle.signatures[0].clone(),
                MultisigSignature::new(2, bundle.signatures[1].signature.clone()),
            ])),
            primary_of(&bundle.signatures[0]),
            policy_witness(&policy),
            TransactionSignatureError::UnknownMultisigSigner,
        ),
    ] {
        let builder = match bundle {
            Some(bundle) => builder.clone().with_multisig_signatures(bundle),
            None => builder.clone(),
        };
        assert_eq!(
            builder.try_build_with_carried_witness(primary, witness),
            Err(error)
        );
    }
}

#[test]
fn try_build_with_multisig_signatures_checks_the_bundle_and_attaches_the_policy() {
    let signers = [checked_random_keypair(), checked_random_keypair()];
    let members: Vec<MultisigMember> = signers
        .iter()
        .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
        .collect();
    let policy = MultisigPolicy::new(2, members.clone()).unwrap();
    let other_policy = MultisigPolicy::new(1, members).unwrap();
    let builder = multisig_builder(0x6B, policy.clone());
    // Each external signer signs the payload and names itself by its index in
    // the policy's canonical member list.
    let entry_of = |signer: &KeyPair| {
        let member = policy
            .member_index(signer.public_key())
            .and_then(|index| u16::try_from(index).ok())
            .expect("each signer is a member");
        MultisigSignature::new(
            member,
            checked_transaction_payload_signature(signer.private_key(), builder.payload()),
        )
    };
    let entries: Vec<MultisigSignature> = signers.iter().map(entry_of).collect();
    let all = || MultisigSignatures::new(entries.clone());

    // Entries out of member order are put in order.
    let external = builder
        .clone()
        .try_build_with_multisig_signatures(
            &policy,
            MultisigSignatures {
                signatures: entries.iter().rev().cloned().collect(),
            },
        )
        .expect("the authority's own policy and member entries build");
    external.verify_signature().unwrap();
    assert_eq!(
        external.bound_authority_witness().unwrap().view(),
        policy_witness(&policy).view()
    );
    let bundle = external.multisig_signatures().expect("multisig bundle");
    assert_eq!(
        bundle
            .signatures
            .iter()
            .map(|entry| entry.member)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(
        external.signature().0,
        bundle.signatures[0].signature,
        "the primary signature is the first entry's"
    );
    assert_eq!(external.payload(), builder.payload());
    // A bundle attached to the builder is merged.
    let [first, second] = <[MultisigSignature; 2]>::try_from(all().signatures).unwrap();
    let merged = builder
        .clone()
        .with_multisig_signatures(MultisigSignatures::new(vec![second.clone()]))
        .try_build_with_multisig_signatures(&policy, MultisigSignatures::new(vec![first.clone()]))
        .expect("the merged bundle builds");
    assert_eq!(merged, external);

    assert_eq!(
        builder
            .clone()
            .try_build_with_multisig_signatures(&other_policy, all()),
        Err(TransactionSignatureError::AuthorityPolicyMismatch)
    );
    let single_authority = TransactionBuilder::new(
        test_network_id(0x6B),
        AccountId::new(signers[0].public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    assert_eq!(
        single_authority.try_build_with_multisig_signatures(&policy, all()),
        Err(TransactionSignatureError::AuthorityPolicyMismatch),
        "no policy controls a single-key authority"
    );
    assert_eq!(
        builder
            .clone()
            .try_build_with_multisig_signatures(&policy, MultisigSignatures::new(Vec::new())),
        Err(TransactionSignatureError::NoSignatures)
    );
    assert_eq!(
        builder.clone().try_build_with_multisig_signatures(
            &policy,
            MultisigSignatures::new(vec![first.clone(), first.clone()])
        ),
        Err(TransactionSignatureError::NonCanonicalMultisigSignatures)
    );
    assert_eq!(
        builder.clone().try_build_with_multisig_signatures(
            &policy,
            MultisigSignatures::new(vec![
                first.clone(),
                MultisigSignature::new(2, second.signature.clone()),
            ])
        ),
        Err(TransactionSignatureError::UnknownMultisigSigner),
        "member index 2 is outside a two-member policy"
    );
    // The signatures are not verified at build: a stranger's signature under
    // a member's index builds, and verification refuses it.
    let stranger = checked_random_keypair();
    let forged = builder
        .clone()
        .try_build_with_multisig_signatures(
            &policy,
            MultisigSignatures::new(vec![
                MultisigSignature::new(
                    0,
                    checked_transaction_payload_signature(
                        stranger.private_key(),
                        builder.payload(),
                    ),
                ),
                second,
            ]),
        )
        .expect("the build does not verify signatures");
    assert!(matches!(
        forged.verify_signature(),
        Err(TransactionSignatureError::CryptoError(_))
    ));
}

#[test]
fn multisig_entries_name_each_signer_by_its_canonical_member_index() {
    let signers = [
        checked_random_keypair(),
        checked_random_keypair(),
        checked_random_keypair(),
    ];
    let members: Vec<MultisigMember> = signers
        .iter()
        .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
        .collect();
    let policy = MultisigPolicy::new(2, members).unwrap();
    let signed = multisig_builder(0x6B, policy.clone()).sign_multisig_with_policy(
        &policy,
        [signers[2].private_key(), signers[0].private_key()],
    );
    signed.verify_signature().unwrap();
    let bundle = signed.multisig_signatures().expect("multisig bundle");
    let mut expected: Vec<u16> = [&signers[2], &signers[0]]
        .iter()
        .map(|signer| u16::try_from(policy.member_index(signer.public_key()).unwrap()).unwrap())
        .collect();
    expected.sort_unstable();
    assert_eq!(
        bundle
            .signatures
            .iter()
            .map(|entry| entry.member)
            .collect::<Vec<_>>(),
        expected,
        "entries are in strictly increasing member order"
    );
    let stranger = checked_random_keypair();
    assert_eq!(
        MultisigSignatures::from_signers(signed.payload(), &policy, [stranger.private_key()]),
        Err(TransactionSignatureError::UnknownMultisigSigner)
    );
    assert_eq!(
        MultisigSignatures::from_signers(
            signed.payload(),
            &policy,
            core::iter::empty::<&PrivateKey>()
        ),
        Err(TransactionSignatureError::NoSignatures)
    );
}

#[test]
fn try_build_with_signature_checks_the_signer_key() {
    let signer = checked_random_keypair();
    let other = checked_random_keypair();
    let builder = TransactionBuilder::new(
        test_network_id(0x6C),
        AccountId::new(signer.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "external signer".into())]);
    let prehash = builder.payload_hash_bytes();
    let signature = iroha_crypto::Signature::try_new(signer.private_key(), &prehash).unwrap();
    let built = builder
        .clone()
        .try_build_with_signature(signature.clone(), signer.public_key())
        .expect("the authority's own key");
    assert_eq!(
        built.bound_authority_witness().unwrap().view(),
        key_witness(signer.public_key()).view()
    );
    built.verify_signature().unwrap();
    assert_eq!(
        builder
            .clone()
            .try_build_with_signature(signature.clone(), other.public_key()),
        Err(TransactionSignatureError::AuthorityKeyMismatch)
    );
    let member = MultisigMember::new(signer.public_key().clone(), 1).unwrap();
    let policy = MultisigPolicy::new(1, vec![member]).unwrap();
    assert_eq!(
        multisig_builder(0x6C, policy).try_build_with_signature(signature, signer.public_key()),
        Err(TransactionSignatureError::UnsupportedMultisigAuthority)
    );
}

#[test]
fn bound_authority_witness_runs_w1_to_w4_and_the_carried_witness_yields_no_key() {
    use crate::account::{AccountClass, AuthorityWitnessRef};

    let signer = checked_random_keypair();
    let transaction = sample_signed_transaction_for(&signer);
    let bound = transaction
        .bound_authority_witness()
        .expect("a signed transaction's witness binds");
    assert_eq!(bound.view().class(), AccountClass::SingleKey);
    assert!(bound.view().binds(transaction.authority()));
    let (algorithm, key) = signer.public_key().to_bytes();
    assert_eq!(bound.view(), AuthorityWitnessRef::Single { algorithm, key });
    assert!(matches!(
        bound.authorizing_keys(),
        Ok(AuthorizingKeys::Single { algorithm: used, key: bytes })
            if used == algorithm && bytes == key
    ));

    let signer = checked_random_keypair();
    let member = MultisigMember::new(signer.public_key().clone(), 1).unwrap();
    let policy = MultisigPolicy::new(1, vec![member]).unwrap();
    let multisig = multisig_builder(0x6D, policy.clone())
        .sign_multisig_with_policy(&policy, [signer.private_key()]);
    let bound = multisig.bound_authority_witness().unwrap();
    assert_eq!(bound.view().class(), AccountClass::Multisig);
    assert!(!bound.view().binds(transaction.authority()));
    let Ok(AuthorizingKeys::Multisig {
        policy: bound_policy,
        members,
    }) = bound.authorizing_keys()
    else {
        panic!("a multisig authority's keys are the referenced members");
    };
    assert_eq!(bound_policy.threshold(), 1);
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].key, signer.public_key().to_bytes().1);

    // The carried value is the field as encoded, for encoding and size
    // accounting.
    let carried = transaction.carried_authority_witness();
    assert_eq!(
        carried.encode(),
        norito::codec::encode_adaptive(&transaction.authority_witness)
    );
    assert_eq!(carried.encoded_len().ok(), Some(carried.encode().len()));

    // A re-pointed transaction keeps its carried witness, which no longer
    // binds: the bound accessor refuses it before anything reads a key.
    let mut replaced = transaction.clone();
    replaced.authority_witness = key_witness(signer.public_key());
    assert_eq!(
        replaced.bound_authority_witness().map(|bound| bound.view()),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
    assert_eq!(
        replaced.carried_authority_witness().encode(),
        norito::codec::encode_adaptive(&key_witness(signer.public_key()))
    );
    assert_ne!(
        replaced.carried_authority_witness(),
        transaction.carried_authority_witness()
    );
}

/// 32 bytes inside Ed25519's structural envelope (step W3) that decode to no
/// key (step A).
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
fn no_witness_key_is_decoded_before_the_binding() {
    let not_a_point = ed25519_non_point();
    let witness = AuthorityWitness::single(Algorithm::Ed25519, not_a_point.to_vec());
    assert!(matches!(
        witness.view().single_public_key(),
        Err(WitnessKeyError::MalformedKey { .. })
    ));
    let mut single = sample_signed_transaction();
    single.authority_witness = witness;
    assert_eq!(
        single.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch),
        "W4 refuses the key before step A would decode it"
    );

    let signer = checked_random_keypair();
    let policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(signer.public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let mut multisig = multisig_builder(0x6F, policy.clone())
        .sign_multisig_with_policy(&policy, [signer.private_key()]);
    multisig.authority_witness = AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
        1,
        1,
        vec![AuthorityWitnessMember::new(
            Algorithm::Ed25519,
            not_a_point.to_vec(),
            1,
        )],
    ));
    assert_eq!(
        multisig.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch),
        "W4 refuses a member key before step A would decode it"
    );

    // With the same witness and its own commitment, W4 passes. The batch
    // precheck must now report the same key error as ordinary verification.
    for mut tx in [single, multisig] {
        tx.payload.authority =
            AccountId::from_id_bytes(tx.authority_witness.commitment_id_bytes().unwrap());
        let referenced = tx
            .bound_authority_witness()
            .unwrap()
            .referenced_keys()
            .unwrap();
        let error = referenced.check_key_encodings().unwrap_err();
        assert!(matches!(
            error,
            TransactionSignatureError::MalformedAuthorityWitness(_)
        ));
        assert_eq!(tx.verify_signature(), Err(error));
    }
}

#[test]
fn the_fee_payment_intent_is_checked_before_the_witness() {
    let other = checked_random_keypair();
    let mut transaction = sample_signed_transaction();
    transaction.authority_witness = key_witness(other.public_key());
    assert_eq!(
        transaction.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
    // Retired fee metadata makes the fee payment intent invalid.
    transaction.payload.metadata.insert(
        "gas_limit".parse().expect("metadata key"),
        iroha_primitives::json::Json::new(10_u64),
    );
    assert!(matches!(
        transaction.verify_signature(),
        Err(TransactionSignatureError::InvalidFeePaymentIntent(_))
    ));
}

#[test]
fn multisig_bundle_checks_run_in_section_5_4_order() {
    let signers = [checked_random_keypair(), checked_random_keypair()];
    let members: Vec<MultisigMember> = signers
        .iter()
        .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
        .collect();
    let policy = MultisigPolicy::new(2, members).unwrap();
    let signed = multisig_builder(0x70, policy.clone())
        .sign_multisig_with_policy(&policy, signers.each_ref().map(KeyPair::private_key));
    signed.verify_signature().unwrap();
    let entries = signed.multisig_signatures().unwrap().signatures.clone();
    assert_eq!(
        entries.iter().map(|entry| entry.member).collect::<Vec<_>>(),
        [0, 1]
    );

    // Members must be strictly increasing, not only distinct: a descending
    // pair whose primary is its first entry is refused, though every
    // signature is valid and the weight suffices.
    let mut descending = signed.clone();
    descending.signature = TransactionSignature(entries[1].signature.clone());
    descending.multisig_signatures = Some(MultisigSignatures {
        signatures: vec![entries[1].clone(), entries[0].clone()],
    });
    assert_eq!(
        descending.verify_signature(),
        Err(TransactionSignatureError::NonCanonicalMultisigSignatures)
    );

    // The primary-signature check comes before the index range check.
    let mut out_of_range = signed.clone();
    out_of_range.signature = TransactionSignature(entries[1].signature.clone());
    out_of_range.multisig_signatures = Some(MultisigSignatures {
        signatures: vec![
            entries[0].clone(),
            MultisigSignature::new(2, entries[1].signature.clone()),
        ],
    });
    assert_eq!(
        out_of_range.verify_signature(),
        Err(TransactionSignatureError::NonCanonicalMultisigSignatures)
    );
    out_of_range.signature = TransactionSignature(entries[0].signature.clone());
    assert_eq!(
        out_of_range.verify_signature(),
        Err(TransactionSignatureError::UnknownMultisigSigner)
    );

    // For a multisig authority, bundle presence (W2b) comes before the
    // witness structure (W3).
    let mut shapeless = signed;
    shapeless.multisig_signatures = None;
    shapeless.authority_witness =
        AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(1, 1, Vec::new()));
    assert_eq!(
        shapeless.verify_signature(),
        Err(TransactionSignatureError::MissingMultisigSignatures)
    );
}

#[test]
fn a_bound_policy_decodes_only_referenced_keys_before_verification() {
    let signer = checked_random_keypair_with_algorithm(Algorithm::Ed25519);
    let valid = signer.public_key().to_bytes().1.to_vec();
    let invalid = ed25519_non_point().to_vec();
    let member = u16::from(valid > invalid);
    let mut keys = [valid, invalid];
    keys.sort();
    let witness = AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
        1,
        1,
        keys.into_iter()
            .map(|key| AuthorityWitnessMember::new(Algorithm::Ed25519, key, 1))
            .collect(),
    ));
    let authority = AccountId::from_id_bytes(witness.commitment_id_bytes().unwrap());
    let builder = TransactionBuilder::new(
        test_network_id(0x71),
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "referenced key".into())]);
    let signature = checked_transaction_payload_signature(signer.private_key(), builder.payload());
    let build = |index| {
        builder
            .clone()
            .with_multisig_signatures(MultisigSignatures::new(vec![MultisigSignature::new(
                index,
                signature.clone(),
            )]))
            .try_build_with_carried_witness(signature.clone().into(), witness.clone())
            .expect("both member indices and the witness bind before decoding any key")
    };
    build(member).verify_signature().unwrap();
    assert!(matches!(
        build(1 - member).verify_signature(),
        Err(TransactionSignatureError::MalformedAuthorityWitness(_))
    ));
}

#[test]
fn every_referenced_member_key_is_decoded_before_any_signature() {
    use crate::account::{AuthorityWitnessRef, CommitmentMember};

    // Drive steps A and S directly. The first entry's signature is a stranger's,
    // which step S refuses, and the second member's key does not decode.
    // Decoding every member first reports the key; interleaving decoding and
    // verification would report the signature.
    let signers = [checked_random_keypair(), checked_random_keypair()];
    let policy = MultisigPolicy::new(
        2,
        signers
            .iter()
            .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let mut transaction = multisig_builder(0x71, policy.clone())
        .sign_multisig_with_policy(&policy, signers.each_ref().map(KeyPair::private_key));
    transaction.verify_signature().unwrap();
    let stranger = checked_random_keypair();
    let refused =
        checked_transaction_payload_signature(stranger.private_key(), transaction.payload());
    transaction.multisig_signatures.as_mut().unwrap().signatures[0].signature = refused;
    let witness = policy_witness(&policy);
    let AuthorityWitnessRef::Multisig(bound_policy) = witness.view() else {
        panic!("a policy witness");
    };
    let not_a_point = ed25519_non_point();
    let members = [
        bound_policy.member(0).unwrap(),
        CommitmentMember {
            algorithm: Algorithm::Ed25519,
            key: &not_a_point,
            weight: 1,
        },
    ];
    assert!(matches!(
        transaction.verify_multisig_signatures(bound_policy, &members),
        Err(TransactionSignatureError::MalformedAuthorityWitness(_))
    ));
    let members = [
        bound_policy.member(0).unwrap(),
        bound_policy.member(1).unwrap(),
    ];
    assert!(matches!(
        transaction.verify_multisig_signatures(bound_policy, &members),
        Err(TransactionSignatureError::CryptoError(_))
    ));
}

#[test]
fn no_truncated_frame_decodes_including_the_one_without_the_witness() {
    use norito::core::DecodeFromSlice as _;

    let transaction = sample_signed_transaction();
    let bytes = norito::codec::encode_adaptive(&transaction);
    let (decoded, used) = SignedTransaction::decode_from_slice(&bytes).unwrap();
    assert_eq!((decoded, used), (transaction.clone(), bytes.len()));
    for cut in 0..bytes.len() {
        assert!(
            SignedTransaction::decode_from_slice(&bytes[..cut]).is_err(),
            "a frame cut at byte {cut} decodes"
        );
    }
    let framed = norito::encode_canonical(&transaction).expect("encode signed transaction");
    assert_eq!(
        norito::decode_canonical::<SignedTransaction>(&framed).unwrap(),
        transaction
    );
    for cut in 0..framed.len() {
        assert!(
            norito::decode_canonical::<SignedTransaction>(&framed[..cut]).is_err(),
            "a canonical frame cut at byte {cut} decodes"
        );
    }
}

#[test]
fn the_witness_is_in_the_envelope_and_outside_the_payload() {
    use iroha_version::codec::{DecodeVersioned as _, EncodeVersioned as _};

    let transaction = sample_signed_transaction();
    let other = checked_random_keypair();
    let mut rewitnessed = transaction.clone();
    rewitnessed.authority_witness = key_witness(other.public_key());
    assert_eq!(rewitnessed.payload(), transaction.payload());
    assert_eq!(
        rewitnessed.hash(),
        transaction.hash(),
        "the identifier ignores it"
    );
    assert_ne!(
        iroha_crypto::HashOf::new(&rewitnessed),
        iroha_crypto::HashOf::new(&transaction),
        "the envelope hash covers it"
    );
    for signed in [&transaction, &rewitnessed] {
        let mut envelope = Vec::new();
        let envelope_len = norito::codec::encode_adaptive_into(signed, &mut envelope).unwrap();
        let identities = signed.canonical_identities().unwrap();
        assert_eq!(identities.envelope_hash, iroha_crypto::HashOf::new(signed));
        assert_eq!(identities.envelope_len, envelope_len);
    }
    let decoded = SignedTransaction::decode_all_versioned(&rewitnessed.encode_versioned()).unwrap();
    assert_eq!(decoded, rewitnessed);
    assert_eq!(decoded.authority_witness, key_witness(other.public_key()));
}

#[test]
fn verify_signature_checks_the_witness_in_section_5_3_order() {
    let signer = checked_random_keypair();
    let other = checked_random_keypair();
    let single = sample_signed_transaction_for(&signer);
    single.verify_signature().unwrap();
    let malformed_key = AuthorityWitness::single(Algorithm::Ed25519, vec![0; 31]);
    let foreign_bundle =
        MultisigSignatures::new(vec![MultisigSignature::new(0, single.signature.0.clone())]);
    let policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(signer.public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let other_policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(other.public_key().clone(), 1).unwrap()],
    )
    .unwrap();

    // W2: a multisig witness for a single-key authority, before W2b's
    // bundle presence.
    let mut variant = single.clone();
    variant.authority_witness = policy_witness(&policy);
    variant.set_multisig_signatures(foreign_bundle.clone());
    assert_eq!(
        variant.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
    // W2b: a bundle on a single-key transaction, before W3's structure.
    let mut bundled = single.clone();
    bundled.authority_witness = malformed_key.clone();
    bundled.set_multisig_signatures(foreign_bundle);
    assert_eq!(
        bundled.verify_signature(),
        Err(TransactionSignatureError::UnexpectedMultisigSignatures)
    );
    // W3: a key outside its algorithm's envelope, before W4's binding.
    let mut malformed = single.clone();
    malformed.authority_witness = malformed_key;
    assert!(matches!(
        malformed.verify_signature(),
        Err(TransactionSignatureError::MalformedAuthorityWitness(_))
    ));
    // W4: a well-formed key that does not bind.
    let mut unbound = single.clone();
    unbound.authority_witness = key_witness(other.public_key());
    assert_eq!(
        unbound.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );

    let multisig = multisig_builder(0x70, policy.clone())
        .sign_multisig_with_policy(&policy, [signer.private_key()]);
    multisig.verify_signature().unwrap();
    // W2: a single-key witness for a multisig authority.
    let mut variant = multisig.clone();
    variant.authority_witness = key_witness(signer.public_key());
    assert_eq!(
        variant.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
    // W2b: no bundle, before W4's binding.
    let mut missing = multisig.clone();
    missing.multisig_signatures = None;
    missing.authority_witness = policy_witness(&other_policy);
    assert_eq!(
        missing.verify_signature(),
        Err(TransactionSignatureError::MissingMultisigSignatures)
    );
    // W3: a threshold above the total weight.
    let (algorithm, key) = signer.public_key().to_bytes();
    let mut shapeless = multisig.clone();
    shapeless.authority_witness = AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
        1,
        2,
        vec![AuthorityWitnessMember::new(algorithm, key.to_vec(), 1)],
    ));
    assert!(matches!(
        shapeless.verify_signature(),
        Err(TransactionSignatureError::MalformedAuthorityWitness(_))
    ));
    // W4: another well-formed policy.
    let mut unbound = multisig;
    unbound.authority_witness = policy_witness(&other_policy);
    assert_eq!(
        unbound.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
}

#[test]
fn witness_key_errors_map_to_their_admission_errors() {
    use crate::account::WitnessKeyError;

    assert_eq!(
        super::witness_key_error_to_signature_error(WitnessKeyError::NotSingleKey),
        TransactionSignatureError::AuthorityWitnessMismatch
    );
    let malformed = WitnessKeyError::MalformedKey {
        algorithm: Algorithm::Ed25519,
        reason: "not a point".to_owned(),
    };
    assert_eq!(
        super::witness_key_error_to_signature_error(malformed.clone()),
        TransactionSignatureError::MalformedAuthorityWitness(malformed.to_string())
    );
}

#[test]
fn fee_metered_bytes_bill_the_payload_frame_and_the_witness() {
    let transaction = sample_signed_transaction();
    // The bill is the encoded canonical frame of the payload plus the bare
    // encoding of the carried witness (section 5.8), and nothing else of the
    // signed envelope around them.
    let billed = super::fee_metered_bytes(&transaction).unwrap();
    let witness = transaction.carried_authority_witness();
    assert_eq!(witness.encoded_len().unwrap(), witness.encode().len());
    assert_eq!(
        billed,
        norito::encode_canonical(transaction.payload())
            .unwrap()
            .len()
            + witness.encode().len()
    );
    assert!(billed < norito::encode_canonical(&transaction).unwrap().len());
    // A quote of the unsigned draft, given the witness its signer attaches,
    // bills the same bytes as the signed transaction.
    assert_eq!(
        super::fee_metered_draft_bytes(transaction.payload(), &transaction.authority_witness)
            .unwrap(),
        billed
    );
    // The witness term of a single Ed25519 key: the bare encoding of
    // `AuthorityWitness::Single { Ed25519, 32 key bytes }`.
    let ed25519 = AuthorityWitness::single(Algorithm::Ed25519, vec![0x11; 32]);
    assert_eq!(
        super::CarriedAuthorityWitness(&ed25519)
            .encoded_len()
            .unwrap(),
        50
    );
    let signer = checked_random_keypair();
    let member = MultisigMember::new(signer.public_key().clone(), 1).unwrap();
    let policy = MultisigPolicy::new(1, vec![member]).unwrap();
    let multisig = multisig_builder(0x6E, policy.clone())
        .sign_multisig_with_policy(&policy, [signer.private_key()]);
    assert_eq!(
        super::fee_metered_draft_bytes(multisig.payload(), &multisig.authority_witness).unwrap(),
        super::fee_metered_bytes(&multisig).unwrap(),
        "a multisig draft quote bills the bytes of its signed transaction"
    );
    let mut without_bundle = multisig.clone();
    without_bundle.multisig_signatures = None;
    assert_eq!(
        super::fee_metered_bytes(&multisig).unwrap(),
        super::fee_metered_bytes(&without_bundle).unwrap(),
        "the multisig bundle stays unbilled"
    );
    // A larger witness is billed more: the one-member policy witness is
    // longer than the single-key witness of the same key.
    let mut single_witness = multisig.clone();
    single_witness.authority_witness = key_witness(signer.public_key());
    let policy_term = multisig.carried_authority_witness().encode().len();
    let key_term = single_witness.carried_authority_witness().encode().len();
    assert!(policy_term > key_term);
    assert_eq!(
        super::fee_metered_bytes(&multisig).unwrap()
            - super::fee_metered_bytes(&single_witness).unwrap(),
        policy_term - key_term,
        "the witness is billed from the flip"
    );
}

/// A bound transaction's keys in one comparable shape, read from either form.
#[derive(Debug, PartialEq)]
enum UsedKeys<'a> {
    Single(Algorithm, &'a [u8]),
    Multisig(
        crate::account::AuthorityWitnessPolicyRef<'a>,
        Vec<crate::account::CommitmentMember<'a>>,
    ),
}

/// The borrowed form, read member by member through its iterator.
fn referenced_form<'a>(
    bound: &BoundAuthorityWitness<'a>,
) -> Result<UsedKeys<'a>, TransactionSignatureError> {
    Ok(match bound.referenced_keys()? {
        ReferencedKeys::Single { algorithm, key } => UsedKeys::Single(algorithm, key),
        ReferencedKeys::Multisig(members) => {
            assert!(!members.is_empty());
            assert_eq!(members.iter().len(), members.len());
            UsedKeys::Multisig(members.policy(), members.iter().collect())
        }
    })
}

/// The owned form.
fn owned_form<'a>(
    bound: &BoundAuthorityWitness<'a>,
) -> Result<UsedKeys<'a>, TransactionSignatureError> {
    Ok(match bound.authorizing_keys()? {
        AuthorizingKeys::Single { algorithm, key } => UsedKeys::Single(algorithm, key),
        AuthorizingKeys::Multisig { policy, members } => UsedKeys::Multisig(policy, members),
    })
}

#[test]
fn referenced_keys_borrow_what_authorizing_keys_owns_in_every_bundle_case() {
    // Two members of different algorithms, so each member's algorithm is
    // read from the policy, not assumed.
    let ed = checked_random_keypair_with_algorithm(Algorithm::Ed25519);
    let secp = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
    let policy = MultisigPolicy::new(
        2,
        [&ed, &secp]
            .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
            .to_vec(),
    )
    .unwrap();
    let signed = multisig_builder(0x72, policy.clone())
        .sign_multisig_with_policy(&policy, [ed.private_key(), secp.private_key()]);
    signed.verify_signature().unwrap();
    let entries = signed.multisig_signatures().unwrap().signatures.clone();
    assert_eq!(
        entries.iter().map(|entry| entry.member).collect::<Vec<_>>(),
        [0, 1]
    );
    // Each member as the policy orders it: algorithm, key payload, weight.
    let canonical: Vec<(Algorithm, Vec<u8>, u16)> = policy
        .members()
        .iter()
        .map(|member| {
            let (algorithm, key) = member.public_key().to_bytes();
            (algorithm, key.to_vec(), member.weight())
        })
        .collect();
    assert_ne!(canonical[0].0, canonical[1].0);
    let with_bundle = |primary: &SignatureOf<model::TransactionPayload>,
                       bundle: Vec<MultisigSignature>| {
        let mut transaction = signed.clone();
        transaction.signature = TransactionSignature(primary.clone());
        transaction.multisig_signatures = Some(MultisigSignatures { signatures: bundle });
        transaction
    };
    let past_the_policy = MultisigSignature::new(2, entries[1].signature.clone());
    // The section 5.4 cases, each with the members it references (as policy
    // indices, in bundle order) or its refusal.
    let cases: [(
        &str,
        SignedTransaction,
        Result<Vec<usize>, TransactionSignatureError>,
    ); 8] = [
        ("both members", signed.clone(), Ok(vec![0, 1])),
        (
            "the second member alone",
            with_bundle(&entries[1].signature, vec![entries[1].clone()]),
            Ok(vec![1]),
        ),
        (
            "an empty bundle",
            with_bundle(&entries[0].signature, Vec::new()),
            Err(TransactionSignatureError::NoSignatures),
        ),
        (
            "descending members",
            with_bundle(
                &entries[1].signature,
                vec![entries[1].clone(), entries[0].clone()],
            ),
            Err(TransactionSignatureError::NonCanonicalMultisigSignatures),
        ),
        (
            "a repeated member",
            with_bundle(
                &entries[0].signature,
                vec![entries[0].clone(), entries[0].clone()],
            ),
            Err(TransactionSignatureError::NonCanonicalMultisigSignatures),
        ),
        (
            "a primary that is not the first entry's",
            with_bundle(&entries[1].signature, entries.clone()),
            Err(TransactionSignatureError::NonCanonicalMultisigSignatures),
        ),
        (
            "an index past the policy behind a wrong primary",
            with_bundle(
                &entries[1].signature,
                vec![entries[0].clone(), past_the_policy.clone()],
            ),
            Err(TransactionSignatureError::NonCanonicalMultisigSignatures),
        ),
        (
            "an index past the policy",
            with_bundle(
                &entries[0].signature,
                vec![entries[0].clone(), past_the_policy],
            ),
            Err(TransactionSignatureError::UnknownMultisigSigner),
        ),
    ];
    for (case, transaction, expected) in &cases {
        let bound = transaction
            .bound_authority_witness()
            .unwrap_or_else(|error| panic!("{case}: the witness binds, got {error:?}"));
        let referenced = referenced_form(&bound);
        assert_eq!(referenced, owned_form(&bound), "{case}");
        match (referenced, expected) {
            (Ok(UsedKeys::Multisig(bound_policy, members)), Ok(indices)) => {
                assert_eq!(bound_policy.threshold(), 2, "{case}");
                let read: Vec<_> = members
                    .iter()
                    .map(|member| (member.algorithm, member.key.to_vec(), member.weight))
                    .collect();
                let expected: Vec<_> = indices
                    .iter()
                    .map(|&index| canonical[index].clone())
                    .collect();
                assert_eq!(read, expected, "{case}");
            }
            (Err(error), Err(expected)) => assert_eq!(&error, expected, "{case}"),
            (other, _) => panic!("{case}: {other:?}, expected {expected:?}"),
        }
    }

    // A single key is both forms at once.
    let single_signer = checked_random_keypair();
    let single = sample_signed_transaction_for(&single_signer);
    let bound = single.bound_authority_witness().unwrap();
    let (algorithm, key) = single_signer.public_key().to_bytes();
    assert_eq!(
        referenced_form(&bound),
        Ok(UsedKeys::Single(algorithm, key))
    );
    assert_eq!(owned_form(&bound), Ok(UsedKeys::Single(algorithm, key)));

    // Steps W1 to W4 refuse before either form exists.
    let mut missing = signed;
    missing.multisig_signatures = None;
    assert_eq!(
        missing.bound_authority_witness().map(|_| ()),
        Err(TransactionSignatureError::MissingMultisigSignatures)
    );
}

#[test]
fn canonical_frame_and_witness_lengths_count_and_refuse_under_an_exhausted_budget() {
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};

    let single = sample_signed_transaction();
    let pair = [
        checked_random_keypair(),
        checked_random_keypair_with_algorithm(Algorithm::Secp256k1),
    ];
    let policy = MultisigPolicy::new(
        2,
        pair.iter()
            .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let multisig = multisig_builder(0x73, policy.clone())
        .sign_multisig_with_policy(&policy, pair.each_ref().map(KeyPair::private_key));
    // The largest witness and bundle: sixteen ML-DSA members, all signing.
    let keys: Vec<KeyPair> = (1..=16_u8)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa))
        .collect();
    let largest_policy = MultisigPolicy::new(
        16,
        keys.iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let largest = multisig_builder(0x74, largest_policy.clone())
        .sign_multisig_with_policy(&largest_policy, keys.iter().map(KeyPair::private_key));
    assert_eq!(largest.signature_count(), 16);

    let refusing = EncodeWorkLimits {
        max_frame_bytes: usize::MAX,
        max_byte_visits: 0,
        max_operations: 0,
        max_depth: 128,
    };
    for (case, transaction) in [
        ("a single key", &single),
        ("a multisig pair", &multisig),
        ("sixteen ML-DSA signers", &largest),
    ] {
        let frame = norito::encode_canonical(transaction).expect("canonical frame");
        assert_eq!(
            transaction.canonical_frame_len().ok(),
            Some(frame.len()),
            "{case}"
        );
        // The witness term of the fee basis: the bare witness encoding.
        let carried = transaction.carried_authority_witness();
        assert_eq!(
            carried.encoded_len().ok(),
            Some(carried.encode().len()),
            "{case}"
        );
        // Under an exhausted encode-work budget each measurement returns the
        // codec's refusal instead of a length or a panic.
        let mut measured = None;
        let mut witness = None;
        let _ = with_bounded_encode_work(refusing, || {
            measured = Some(transaction.canonical_frame_len());
            witness = Some(carried.encoded_len());
            Ok(())
        });
        assert!(matches!(measured, Some(Err(_))), "{case}: {measured:?}");
        assert!(matches!(witness, Some(Err(_))), "{case}: {witness:?}");
    }
}
