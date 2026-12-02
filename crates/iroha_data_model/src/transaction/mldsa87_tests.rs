//! Exact framing, immutable selection markers, member identity and weighted proof controls.

use super::*;
use crate::{
    account::AccountId,
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent},
};

fn builder(authority: AccountId) -> TransactionBuilder {
    let network = crate::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"ML-DSA-87 selection test",
    )));
    let fees = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            crate::checked_container_refusal_controls::definition(),
            7_u32.into(),
        )],
        None,
    );
    TransactionBuilder::new(network, authority, fees).with_instructions([crate::isi::Log::new(
        crate::Level::INFO,
        "selected authorization".into(),
    )])
}

#[test]
fn requires_the_exact_canonical_marker_and_preserves_generic_signature_verification() {
    let key = iroha_crypto::KeyPair::from_seed(vec![17; 32], Algorithm::Ed25519);
    let b = builder(AccountId::new(key.public_key().clone()));
    let id = DefinitionId([0xa3; 32]);
    assert_eq!(requested_definition(b.payload()).unwrap(), None);
    let b = b.with_mldsa87_definition(id).unwrap();
    assert_eq!(requested_definition(b.payload()).unwrap(), Some(id));
    assert!(
        b.clone()
            .with_mldsa87_definition(DefinitionId([0; 32]))
            .is_err()
    );
    let ordinary = b.clone().try_sign(key.private_key()).unwrap();
    ordinary.verify_signature().unwrap();
    let ordinary_frame = AuthorizationProofRef::Classic(ordinary.signature().payload().payload())
        .encode(Algorithm::Ed25519)
        .unwrap();
    let marked_classic = b.clone().build_with_signature(ordinary_frame);
    assert!(matches!(
        verify_authorization(&marked_classic, id, |_| true),
        Err(Error::MissingMlDsa87)
    ));
    assert!(verify_authorization(&ordinary, id, |_| true).is_err());
    let mut wrong_type = b.payload().clone();
    wrong_type.metadata.insert(
        DEFINITION_METADATA_KEY.parse().unwrap(),
        iroha_primitives::json::Json::from_raw_json("true".into()).unwrap(),
    );
    assert!(matches!(
        requested_definition(&wrong_type),
        Err(Error::Definition)
    ));
    for value in [hex::encode_upper(id.0), "f".repeat(63), "0".repeat(12000)] {
        let mut payload = b.payload().clone();
        payload
            .metadata
            .insert(DEFINITION_METADATA_KEY.parse().unwrap(), value.as_str());
        assert!(matches!(
            requested_definition(&payload),
            Err(Error::Definition)
        ));
    }
}

#[test]
fn kind_and_fixed_geometry_admit_only_the_complete_original_member_frames() {
    let classic = Algorithm::Ed25519;
    let mut short = [2u8; 65];
    short[0] = 0;
    assert!(matches!(
        AuthorizationProofRef::decode(&short, classic),
        Ok(AuthorizationProofRef::Classic(_))
    ));
    assert!(AuthorizationProofRef::decode(&short[..64], classic).is_err());
    assert!(AuthorizationProofRef::decode(&[0; 66], classic).is_err());
    let mut raw = vec![42; ML_DSA_87_MEMBER_BYTES];
    raw[0] = 1;
    raw[1..9].copy_from_slice(&0x0102_0304_0506_0708u64.to_le_bytes());
    let proof = AuthorizationProofRef::decode(&raw, classic).unwrap();
    let AuthorizationProofRef::MlDsa87 {
        generation,
        public_key,
        signature,
    } = proof
    else {
        panic!("expected ML-DSA-87 member");
    };
    assert_eq!(generation.get(), 0x0102_0304_0506_0708);
    assert_eq!(public_key.as_bytes().as_ptr(), raw[9..].as_ptr());
    assert_eq!(
        hex::encode(public_key_digest(public_key).as_ref()),
        "fe3b3fcda7e77d20194dcf675a9c6efc0c2c9ab8d57ffdddf29b002ea49844b7"
    );
    assert_eq!(signature.as_bytes().as_ptr(), raw[KEY_END..].as_ptr());
    assert_eq!(proof.encode(classic).unwrap().payload(), raw);
    for end in [0, 1, 8, 9, KEY_END - 1, KEY_END, raw.len() - 1] {
        assert!(AuthorizationProofRef::decode(&raw[..end], classic).is_err());
    }
    raw.push(0);
    assert!(AuthorizationProofRef::decode(&raw, classic).is_err());
    raw.pop();
    raw[0] = 2;
    assert!(AuthorizationProofRef::decode(&raw, classic).is_err());
    raw[0] = 1;
    raw[1..9].fill(0);
    assert!(AuthorizationProofRef::decode(&raw, classic).is_err());
}

#[test]
fn signing_hash_matches_fixed_cross_language_frame() {
    let mut rfc8032 = [0; 32];
    hex::decode_to_slice(
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        &mut rfc8032,
    )
    .unwrap();
    let signer = PublicKey::from_bytes(Algorithm::Ed25519, &rfc8032).unwrap();
    let key_bytes = [42; mldsa87::PUBLIC_KEY_BYTES];
    let key = mldsa87::PublicKey::from_bytes(&key_bytes).unwrap();
    let message = signing_hash(
        DefinitionId([0x23; 32]),
        HashOf::from_untyped_unchecked(Hash::prehashed([0x67; 32])),
        &signer,
        NonZeroU64::new(0x0102_0304_0506_0708).unwrap(),
        key,
    )
    .unwrap();
    assert_eq!(
        hex::encode(message.as_ref()),
        "d908ce0e244639fd9154c857f2b10407abd97349ef043b4823bd960285bdf417"
    );
}

#[cfg(feature = "pqc")]
#[test]
fn original_member_and_exact_enrollment_are_signed_in_single_and_mixed_multisig_transactions() {
    use crate::account::controller::{MultisigMember, MultisigPolicy};
    let original = iroha_crypto::KeyPair::from_seed(vec![31; 32], Algorithm::Ed25519);
    let ordinary = iroha_crypto::KeyPair::from_seed(vec![32; 32], Algorithm::Ed25519);
    let pq = mldsa87::KeyPair::from_seed(b"enrolled ML-DSA member").unwrap();
    let gen1 = NonZeroU64::MIN;
    let id = DefinitionId([23; 32]);
    let pq_signer = SigningMember::MlDsa87 {
        signer: original.public_key(),
        generation: gen1,
        key: &pq,
    };
    let single = builder(AccountId::new(original.public_key().clone()))
        .sign_with_mldsa87_definition(id, &[pq_signer])
        .unwrap();
    assert!(single.verify_signature().is_err());
    let checked = verify_authorization(&single, id, |_| false).unwrap();
    let bindings = checked.bindings().collect::<Vec<_>>();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].signer, original.public_key());
    assert_eq!(bindings[0].public_key, pq.public_key());
    assert_eq!(bindings[0].generation, gen1);
    assert!(verify_authorization(&single, DefinitionId([24; 32]), |_| true).is_err());
    for offset in [1, 9, KEY_END, ML_DSA_87_MEMBER_BYTES - 1] {
        let mut bytes = single.signature().payload().payload().to_vec();
        bytes[offset] ^= 2;
        let mut broken = single.clone();
        broken.signature.0 = iroha_crypto::SignatureOf::from_signature(
            iroha_crypto::Signature::from_owned_bytes(bytes),
        );
        assert!(verify_authorization(&broken, id, |_| true).is_err());
    }
    let mut altered = single.clone();
    altered.payload.creation_time_ms += 1;
    assert!(verify_authorization(&altered, id, |_| true).is_err());
    let policy = MultisigPolicy::new(
        3,
        vec![
            MultisigMember::new(original.public_key().clone(), 2).unwrap(),
            MultisigMember::new(ordinary.public_key().clone(), 1).unwrap(),
        ],
    )
    .unwrap();
    let mb = builder(AccountId::new_multisig(policy));
    assert!(
        mb.clone()
            .sign_with_mldsa87_definition(id, &[pq_signer])
            .is_err()
    );
    assert!(
        mb.clone()
            .sign_with_mldsa87_definition(
                id,
                &[
                    SigningMember::Classic(original.private_key()),
                    SigningMember::Classic(ordinary.private_key())
                ]
            )
            .is_err()
    );
    // Both registered identities deliberately use the same external key and
    // generation. Substituting the first signature for the second then isolates
    // the original member identity in the signed preimage.
    let twice = mb
        .clone()
        .sign_with_mldsa87_definition(
            id,
            &[
                pq_signer,
                SigningMember::MlDsa87 {
                    signer: ordinary.public_key(),
                    generation: gen1,
                    key: &pq,
                },
            ],
        )
        .unwrap();
    assert_eq!(
        verify_authorization(&twice, id, |_| false)
            .unwrap()
            .bindings()
            .count(),
        2
    );
    let mut substituted = twice;
    let entries = &mut substituted.multisig_signatures.as_mut().unwrap().signatures;
    entries[1].signature = entries[0].signature.clone();
    assert!(matches!(
        verify_authorization(&substituted, id, |_| false),
        Err(Error::MlDsa87(mldsa87::VerificationError::Signature))
    ));
    let mixed = mb
        .sign_with_mldsa87_definition(
            id,
            &[pq_signer, SigningMember::Classic(ordinary.private_key())],
        )
        .unwrap();
    assert!(matches!(
        verify_authorization(&mixed, id, |_| false),
        Err(Error::ClassicPolicy)
    ));
    assert_eq!(
        verify_authorization(&mixed, id, |a| a == Algorithm::Ed25519)
            .unwrap()
            .bindings()
            .count(),
        1
    );
    let mut wrong = mixed.clone();
    wrong
        .multisig_signatures
        .as_mut()
        .unwrap()
        .signatures
        .swap(0, 1);
    assert!(verify_authorization(&wrong, id, |_| true).is_err());
    let mut wrong = mixed.clone();
    wrong.signature.0 = wrong.multisig_signatures().unwrap().signatures[1]
        .signature
        .clone();
    assert!(verify_authorization(&wrong, id, |_| true).is_err());
    let mut wrong = mixed.clone();
    let entries = &mut wrong.multisig_signatures.as_mut().unwrap().signatures;
    entries[1] = entries[0].clone();
    assert!(verify_authorization(&wrong, id, |_| true).is_err());
    let wire = mixed.encode_wire_v1().unwrap();
    use iroha_version::codec::DecodeVersioned as _;
    let replay = SignedTransaction::decode_all_versioned(&wire).unwrap();
    assert_eq!(replay, mixed);
    assert_eq!(
        verify_authorization(&replay, id, |_| true)
            .unwrap()
            .bindings()
            .count(),
        1
    );
}
