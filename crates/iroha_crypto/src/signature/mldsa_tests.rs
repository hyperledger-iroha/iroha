//! Envelope, error-ordering, and borrowed-material controls for ML-DSA.

use super::*;
use crate::{
    Algorithm, ML_DSA_65_PUBLIC_KEY_BYTES, PublicKey, PublicKeyCompact, PublicKeyMaterial,
    Signature,
};

#[test]
fn key_rejection_preserves_exact_diagnostics_and_precedence() {
    let bytes = [0x51; ML_DSA_65_PUBLIC_KEY_BYTES + 1];
    for length in [
        0,
        1,
        ML_DSA_65_PUBLIC_KEY_BYTES - 1,
        ML_DSA_65_PUBLIC_KEY_BYTES + 1,
    ] {
        assert_eq!(
            validate_public_key(Parameters::Dsa65, &bytes[..length]),
            Err(KeyRejection::Length)
        );
        assert_eq!(
            verify(Parameters::Dsa65, &bytes[..length], &[], b""),
            Err(Rejection::Key(KeyRejection::Length))
        );
        let malformed = PublicKey(PublicKeyCompact::new(Algorithm::MlDsa, &bytes[..length]));
        let error = Signature::from_bytes(&[])
            .verify(&malformed, b"")
            .unwrap_err();
        assert!(
            matches!(error, Error::Parse(ParseError::Invalid(ref text)) if text == "invalid ML-DSA public key length")
        );
    }
    let zero = [0; ML_DSA_65_PUBLIC_KEY_BYTES];
    assert_eq!(
        validate_public_key(Parameters::Dsa65, &zero),
        Err(KeyRejection::AllZero)
    );
    assert_eq!(
        verify(Parameters::Dsa65, &zero, &[], b""),
        Err(Rejection::Key(KeyRejection::AllZero))
    );
    assert_eq!(
        KeyRejection::AllZero.into_parse_error().to_string(),
        "invalid ML-DSA public key: all-zero material"
    );
    assert!(matches!(
        Rejection::Signature.into_error(),
        Error::BadSignature
    ));
}

#[test]
fn canonical_mldsa_material_borrows_original_bytes_and_never_enters_cache() {
    let bytes = [0x51; ML_DSA_65_PUBLIC_KEY_BYTES];
    let material = crate::parse_public_key_material(Algorithm::MlDsa, &bytes).unwrap();
    let PublicKeyMaterial::MlDsa(Parameters::Dsa65, borrowed) = material else {
        panic!("ML-DSA must remain borrowed")
    };
    assert!(core::ptr::eq(borrowed.as_ptr(), bytes.as_ptr()));
    let key = PublicKeyMaterial::MlDsa(Parameters::Dsa65, borrowed).into_public_key();
    assert_eq!(key.to_bytes(), (Algorithm::MlDsa, bytes.as_slice()));
    super::super::PUBLIC_KEY_FULL_CACHE.with(|cache| cache.borrow_mut().clear());
    for _ in 0..3 {
        let parsed = super::super::public_key_material_cached(&key).unwrap();
        let PublicKeyMaterial::MlDsa(Parameters::Dsa65, borrowed) = parsed else {
            panic!("ML-DSA must remain borrowed")
        };
        assert!(core::ptr::eq(borrowed.as_ptr(), key.to_bytes().1.as_ptr()));
        assert_eq!(
            Signature::from_bytes(&[]).verify(&key, b""),
            Err(Error::BadSignature)
        );
        assert_eq!(
            super::super::PUBLIC_KEY_FULL_CACHE.with(|cache| cache.borrow().len()),
            0
        );
    }
}

#[test]
fn malformed_key_is_rejected_before_keypair_algorithm_mismatch() {
    let pair = crate::KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519);
    let malformed = PublicKey(PublicKeyCompact::new(Algorithm::MlDsa, &[]));
    let error = crate::KeyPair::new(malformed, pair.private_key().clone()).unwrap_err();
    assert!(
        matches!(error, Error::Parse(ParseError::Invalid(ref text)) if text == "invalid ML-DSA public key length")
    );
}

#[test]
fn signature_geometry_and_batch_errors_remain_deterministic() {
    let key = [0x51; ML_DSA_65_PUBLIC_KEY_BYTES];
    for signature in [&[][..], &[0x51][..], &[0; 3309][..], &[0x51; 3310][..]] {
        assert_eq!(
            verify(Parameters::Dsa65, &key, signature, b""),
            Err(Rejection::Signature)
        );
        assert_eq!(
            crate::pqc_verify_batch_deterministic(
                crate::MlDsaSuite::MlDsa65,
                &[b""],
                &[signature],
                &[&key]
            ),
            Err(Error::BadSignature)
        );
    }
    // A well-formed signature reaches the relation: a build without the verifier reports it
    // unavailable, and a build with it refuses this forged one.
    let forged = [0x51; 3309];
    assert_eq!(
        verify_with_context(Parameters::Dsa65, &key, &[1; 256], &forged, b""),
        Err(Rejection::Signature)
    );
    #[cfg(feature = "pqc")]
    assert_eq!(
        verify(Parameters::Dsa65, &key, &forged, b""),
        Err(Rejection::Signature)
    );
    #[cfg(not(feature = "pqc"))]
    assert_eq!(
        verify(Parameters::Dsa65, &key, &forged, b""),
        Err(Rejection::UnsupportedImplementation(
            UnsupportedImplementation {
                algorithm: Algorithm::MlDsa,
                operation: CryptoOperation::VerifySignature,
            }
        ))
    );
    assert!(matches!(
        crate::pqc_verify_batch_deterministic(crate::MlDsaSuite::MlDsa65, &[], &[], &[]),
        Err(Error::BadSignature)
    ));
    assert!(matches!(
        crate::pqc_verify_batch_deterministic(crate::MlDsaSuite::MlDsa65, &[b""], &[], &[&key]),
        Err(Error::BadSignature)
    ));
}

#[cfg(not(feature = "pqc"))]
#[test]
fn batch_unavailable_reports_the_selected_suite_after_key_admission() {
    use crate::{MlDsaSuite, pqc_verify_aggregate, pqc_verify_batch_deterministic};
    for (suite, expected) in [
        (
            MlDsaSuite::MlDsa44,
            Error::UnsupportedMlDsaSuite(MlDsaSuite::MlDsa44),
        ),
        (
            MlDsaSuite::MlDsa65,
            Error::UnsupportedImplementation(UnsupportedImplementation {
                algorithm: Algorithm::MlDsa,
                operation: CryptoOperation::VerifySignature,
            }),
        ),
        (
            MlDsaSuite::MlDsa87,
            Error::UnsupportedImplementation(UnsupportedImplementation {
                algorithm: Algorithm::MlDsa87,
                operation: CryptoOperation::VerifySignature,
            }),
        ),
    ] {
        let key = vec![1; suite.public_key_len()];
        let zeros = vec![0; key.len()];
        let signature = vec![1; suite.signature_len()];
        for verify in [pqc_verify_batch_deterministic, pqc_verify_aggregate] {
            for invalid in [&zeros[..], &key[..key.len() - 1]] {
                assert_eq!(
                    verify(suite, &[b""], &[&signature], &[invalid]),
                    Err(Error::BadSignature)
                );
            }
            // Every member of the batch is checked, and a signature of the wrong width is
            // refused as a build with the verifier refuses it.
            let zero_proof = vec![0; suite.signature_len()];
            for invalid in [&signature[..signature.len() - 1], &[][..], &zero_proof[..]] {
                assert_eq!(
                    verify(suite, &[b"", b""], &[&signature, invalid], &[&key, &key]),
                    Err(Error::BadSignature)
                );
            }
            assert_eq!(
                verify(
                    suite,
                    &[b"", b""],
                    &[&signature, &signature],
                    &[&key, &zeros]
                ),
                Err(Error::BadSignature)
            );
            assert_eq!(
                verify(suite, &[b""], &[&signature], &[&key]).unwrap_err(),
                expected
            );
        }
    }
}

#[test]
fn mldsa87_framing_and_rejections_are_suite_specific() {
    use crate::{
        ML_DSA_87_PUBLIC_KEY_BYTES, ML_DSA_87_SIGNATURE_BYTES, mldsa65_parse_signature,
        mldsa87_parse_signature, mldsa87_validate_signature_encoding,
    };
    let bytes = [1; ML_DSA_87_SIGNATURE_BYTES];
    assert_eq!(
        crate::test_allocations::without_allocations(|| mldsa87_validate_signature_encoding(
            &bytes
        )),
        Ok(())
    );
    assert_eq!(mldsa87_parse_signature(&bytes).unwrap().payload(), &bytes);
    assert_eq!(mldsa65_parse_signature(&bytes), Err(Error::BadSignature));
    assert_eq!(
        mldsa87_parse_signature(&bytes[..crate::ML_DSA_65_SIGNATURE_BYTES]),
        Err(Error::BadSignature)
    );
    assert!(matches!(
        mldsa87_parse_signature(&[0; 32]),
        Err(Error::Parse(_))
    ));
    assert_eq!(
        validate_public_key(Parameters::Dsa87, &[0; ML_DSA_87_PUBLIC_KEY_BYTES]),
        Err(KeyRejection::AllZero)
    );
    assert_eq!(
        verify(
            Parameters::Dsa87,
            &[0; ML_DSA_65_PUBLIC_KEY_BYTES],
            &[],
            &[]
        ),
        Err(Rejection::Key(KeyRejection::Length))
    );
}

#[cfg(feature = "pqc")]
#[test]
fn mldsa87_key_and_signature_roundtrip_through_the_protocol() {
    use crate::{ExposedPrivateKey, KeyPair, PrivateKey};
    let algorithm = Algorithm::MlDsa87;
    let seed = vec![0x39; 32];
    let pair = KeyPair::try_from_seed(seed.clone(), algorithm).unwrap();
    let other = KeyPair::try_from_seed(seed.clone(), Algorithm::MlDsa).unwrap();
    let replay = KeyPair::try_from_seed(seed, algorithm).unwrap();
    assert_eq!(pair.public_key(), replay.public_key());
    assert_eq!(replay.private_key(), pair.private_key());
    let public = pair.public_key();
    let (id, bytes) = public.try_to_bytes().unwrap();
    assert_eq!(id, algorithm);
    assert_eq!(bytes.len(), crate::ML_DSA_87_PUBLIC_KEY_BYTES);
    assert!(PublicKey::from_bytes(Algorithm::MlDsa, bytes).is_err());
    assert!(public.to_string().starts_with("9224a014"));
    assert_eq!(public.to_string().parse::<PublicKey>().unwrap(), *public);
    let norito = norito::encode_canonical(public).unwrap();
    assert_eq!(
        norito::decode_canonical::<PublicKey>(&norito).unwrap(),
        *public
    );
    let json = norito::json::to_json(public).unwrap();
    assert_eq!(norito::json::from_str::<PublicKey>(&json).unwrap(), *public);
    let secret = pair.private_key();
    let (id, mut sk) = secret.to_bytes();
    assert_eq!(id, algorithm);
    assert_eq!(sk.len(), crate::ML_DSA_87_SECRET_KEY_BYTES);
    assert!(PrivateKey::from_bytes(Algorithm::MlDsa, &sk).is_err());
    assert_eq!(PublicKey::from_private_key(secret).unwrap(), *public);
    let exposed = ExposedPrivateKey(secret.clone()).to_string();
    assert!(exposed.starts_with("9926a026"));
    assert_eq!(exposed.parse::<ExposedPrivateKey>().unwrap().0, *secret);
    sk[128] = 0xff;
    assert!(PrivateKey::from_bytes(algorithm, &sk).is_err());
    let message = b"suite-bound verification";
    let context = b"iroha.crypto.test";
    let signature = Signature::try_new_with_context(secret, context, message).unwrap();
    assert_eq!(signature.payload().len(), crate::ML_DSA_87_SIGNATURE_BYTES);
    signature
        .verify_with_context(public, context, message)
        .unwrap();
    assert!(
        signature
            .verify_with_context(public, b"changed", message)
            .is_err()
    );
    assert!(
        signature
            .verify_with_context(other.public_key(), context, message)
            .is_err()
    );
    assert!(signature.verify(public, message).is_err());
    assert!(Signature::try_new_with_context(secret, &[0; 256], message).is_err());
}
