//! Separation from account key encodings and native fixed-suite authorization tests.

use super::{PUBLIC_KEY_BYTES, PublicKey, SIGNATURE_BYTES, Signature, VerificationError};
use crate::test_allocations::without_allocations;

#[test]
fn fixed_encodings_reject_wrong_suites_without_retaining_bytes() {
    let key = [1; PUBLIC_KEY_BYTES];
    let signature = [2; SIGNATURE_BYTES];
    without_allocations(|| {
        assert!(core::ptr::eq(
            PublicKey::from_bytes(&key).unwrap().as_bytes(),
            &key
        ));
        assert!(core::ptr::eq(
            Signature::from_bytes(&signature).unwrap().as_bytes(),
            &signature
        ));
        assert_eq!(
            PublicKey::from_bytes(&[0; PUBLIC_KEY_BYTES]),
            Err(VerificationError::PublicKey)
        );
        assert_eq!(
            PublicKey::from_bytes(&key[..crate::ML_DSA_65_PUBLIC_KEY_BYTES]),
            Err(VerificationError::PublicKey)
        );
        assert_eq!(
            Signature::from_bytes(&[0; SIGNATURE_BYTES]),
            Err(VerificationError::Signature)
        );
        assert_eq!(
            Signature::from_bytes(&signature[..crate::ML_DSA_65_SIGNATURE_BYTES]),
            Err(VerificationError::Signature)
        );
    });
    assert_eq!(crate::Algorithm::try_from(11), Err(()));
    assert!(<crate::Algorithm as norito::core::DecodeFromSlice>::decode_from_slice(&[11]).is_err());
    assert!(norito::json::from_str::<crate::Algorithm>(r#""ml-dsa-87""#).is_err());
    let public_multihash = format!("9224a014{}", hex::encode_upper(key));
    assert!(public_multihash.parse::<crate::PublicKey>().is_err());
    assert!(crate::PublicKey::from_bytes(crate::Algorithm::MlDsa, &key).is_err());
}

#[cfg(feature = "pqc")]
#[test]
fn typed_signers_recover_keys_and_bind_the_exact_context() {
    use super::{KeyPair, SECRET_KEY_BYTES};
    use soranet_pq::{HedgedRngSeed, MlDsaSuite, deterministic_chacha20_rng};

    assert!(KeyPair::from_seed(&[]).is_err());
    assert!(KeyPair::from_seed(&[0; 32]).is_err());
    assert!(KeyPair::from_fips_seed(&[0; 32]).is_err());
    let key = KeyPair::from_seed(&[0x39; 32]).unwrap();
    let same = KeyPair::from_seed(&[0x39; 32]).unwrap();
    assert_eq!(same.public_key(), key.public_key());
    assert_eq!(key.secret_key_bytes().len(), SECRET_KEY_BYTES);
    let recovered = KeyPair::from_secret_key(key.secret_key_bytes()).unwrap();
    assert_eq!(recovered.public_key(), key.public_key());
    let mut inconsistent = zeroize::Zeroizing::new(key.secret_key_bytes().to_vec());
    inconsistent[64] ^= 1;
    assert!(KeyPair::from_secret_key(&inconsistent).is_err());
    assert!(KeyPair::from_secret_key(&inconsistent[..100]).is_err());
    let other = KeyPair::generate().unwrap();
    assert_ne!(other.public_key(), key.public_key());

    let context = b"typed authorization test";
    let message = b"transaction bytes";
    let mut rng =
        deterministic_chacha20_rng(HedgedRngSeed::from_entropy([17; 32]), b"ML-DSA-87 fixture");
    for signed in [
        key.sign(context, message).unwrap(),
        recovered
            .sign_with_hedged_rng(context, message, &mut rng)
            .unwrap(),
    ] {
        let signature = Signature::from_bytes(signed.as_bytes()).unwrap();
        assert_eq!(key.public_key().verify(context, message, signature), Ok(()));
        soranet_pq::verify_mldsa(
            MlDsaSuite::MlDsa87,
            key.public_key().as_bytes(),
            context,
            message,
            signature.as_bytes(),
        )
        .unwrap();
        for wrong_context in [&[][..], b"changed"] {
            assert_eq!(
                key.public_key().verify(wrong_context, message, signature),
                Err(VerificationError::Signature)
            );
        }
        assert_eq!(
            key.public_key().verify(context, b"changed", signature),
            Err(VerificationError::Signature)
        );
        assert_eq!(
            other.public_key().verify(context, message, signature),
            Err(VerificationError::Signature)
        );
        assert_eq!(
            key.public_key().verify(&[1; 256], message, signature),
            Err(VerificationError::Context)
        );
    }
    assert!(key.sign(&[1; 256], message).is_err());
}

#[cfg(not(feature = "pqc"))]
#[test]
fn geometry_remains_recognizable_without_a_local_verifier() {
    let public = PublicKey::from_bytes(&[1; PUBLIC_KEY_BYTES]).unwrap();
    let signature = Signature::from_bytes(&[2; SIGNATURE_BYTES]).unwrap();
    assert_eq!(
        public.verify(b"selected", b"message", signature),
        Err(VerificationError::Unavailable)
    );
}
