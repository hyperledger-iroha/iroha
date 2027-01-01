//! Differential coverage of the strict Ed25519 relations against their spelling
//! at revision 74b191ead3.
//!
//! The `baseline_*` functions restate the former key parser, strict `R` relation,
//! signature parser, uncached admission verifier, ordinary verifier and batch
//! verifier with curve25519-dalek's own `compress` round trip, constant-time
//! `is_torsion_free` and `verify_strict`. Every Ed25519 entrypoint must return
//! exactly their verdict, including the typed rejection, for constructed edge
//! cases, the repository's vector sets and a seeded random corpus.

use super::super::{
    Ed25519Sha512, KeyRejection, reset_batch_cache_counters_for_tests,
    reset_verify_ok_cache_for_tests, signature_parse_calls_for_tests,
    uncached_batch_verify_calls_for_tests,
};
use crate::{
    Algorithm, Error, ParseError, PublicKey, PublicKeyCompact, Signature,
    ed25519_public_key_is_valid,
};
use curve25519_dalek::{
    constants::{ED25519_BASEPOINT_POINT, EIGHT_TORSION},
    edwards::{CompressedEdwardsY, EdwardsPoint},
    scalar::Scalar,
    traits::IsIdentity,
};
use ed25519_dalek::{Signature as DalekSignature, SigningKey, VerifyingKey};
use hex_literal::hex;
use rand::{Rng, SeedableRng};
use sha2::{Digest, Sha512};
use signature::Signer as _;

/// Little-endian bytes of the group order `L`.
const ORDER: [u8; 32] = hex!("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010");

// ------------------------------------------------------------------ reference

// Keep the reference independent of candidate helpers, including both point predicates.
fn baseline_key(bytes: &[u8]) -> Result<VerifyingKey, KeyRejection> {
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| KeyRejection::Length(bytes.len()))?;
    if bytes == [0; 32] {
        return Err(KeyRejection::AllZero);
    }
    let point = CompressedEdwardsY(bytes)
        .decompress()
        .ok_or(KeyRejection::Encoding)?;
    if point.compress().to_bytes() != bytes {
        return Err(KeyRejection::NonCanonical);
    }
    if point.is_small_order() {
        return Err(KeyRejection::SmallOrder);
    }
    if !point.is_torsion_free() {
        return Err(KeyRejection::Torsion);
    }
    Ok(VerifyingKey::from(point))
}

/// The former `validate_signature_r_for_strict_batch`.
fn baseline_strict_r(signature: &[u8]) -> Result<(), Error> {
    let r_bytes: [u8; 32] = signature
        .get(..32)
        .ok_or(Error::BadSignature)?
        .try_into()
        .map_err(|_| Error::BadSignature)?;
    let r_point = CompressedEdwardsY(r_bytes)
        .decompress()
        .ok_or(Error::BadSignature)?;
    if r_point.is_small_order()
        || !r_point.is_torsion_free()
        || r_point.compress().as_bytes() != &r_bytes
    {
        return Err(Error::BadSignature);
    }
    Ok(())
}

/// The former `Ed25519Sha512::parse_signature`.
fn baseline_parse_signature(bytes: &[u8]) -> Result<DalekSignature, Error> {
    let signature = DalekSignature::try_from(bytes).map_err(|_| Error::BadSignature)?;
    baseline_strict_r(bytes)?;
    Ok(signature)
}

/// The former `Ed25519Sha512::verify_uncached`: it compared the recompressed
/// point with the raw `R` bytes.
fn baseline_verify_uncached(
    message: &[u8],
    signature: &[u8],
    key: &VerifyingKey,
) -> Result<(), Error> {
    let signature = baseline_parse_signature(signature)?;
    let s = Option::<Scalar>::from(Scalar::from_canonical_bytes(*signature.s_bytes()))
        .ok_or(Error::BadSignature)?;
    let a = CompressedEdwardsY(key.to_bytes())
        .decompress()
        .ok_or(Error::BadSignature)?;
    if a.is_small_order() {
        return Err(Error::BadSignature);
    }
    let digest = Sha512::new()
        .chain_update(signature.r_bytes())
        .chain_update(key.as_bytes())
        .chain_update(message)
        .finalize();
    let k = Scalar::from_bytes_mod_order_wide(&digest.into());
    let expected = EdwardsPoint::vartime_double_scalar_mul_basepoint(&k, &-a, &s);
    if expected.compress().as_bytes() == signature.r_bytes() {
        Ok(())
    } else {
        Err(Error::BadSignature)
    }
}

/// The former admission relation: strict key first, then the uncached verifier.
fn baseline_admission(key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), Error> {
    let key = baseline_key(key).map_err(KeyRejection::into_parse_error)?;
    baseline_verify_uncached(message, signature, &key)
}

/// The former ordinary `Ed25519Sha512::verify` relation below its success cache,
/// for any dalek key, including ZIP-215 keys that Iroha's parser rejects.
fn baseline_verify(message: &[u8], signature: &[u8], key: &VerifyingKey) -> Result<(), Error> {
    let s = DalekSignature::try_from(signature).map_err(|e| ParseError::Invalid(e.to_string()))?;
    baseline_strict_r(signature)?;
    key.verify_strict(message, &s)
        .map_err(|_| Error::BadSignature)
}

/// The former uncached batch relation: strict parse of every signature, then the
/// configured batch backend.
fn baseline_batch(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    keys: &[VerifyingKey],
) -> Result<(), Error> {
    let parsed = signatures
        .iter()
        .map(|signature| baseline_parse_signature(signature))
        .collect::<Result<Vec<_>, _>>()?;
    #[cfg(feature = "ecc-batch")]
    {
        ed25519_dalek::verify_batch(messages, &parsed, keys).map_err(|_| Error::BadSignature)
    }
    #[cfg(not(feature = "ecc-batch"))]
    {
        for ((message, signature), key) in messages.iter().zip(&parsed).zip(keys) {
            key.verify_strict(message, signature)
                .map_err(|_| Error::BadSignature)?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ comparison

/// Compare every entrypoint with the reference for one triple; return the
/// reference admission verdict.
#[track_caller]
fn check(key: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    let expected = baseline_admission(key, msg, sig);

    // Debug admission uses the stack-only equation. Exercise the native verifier
    // on the same corpus, including the exact key and signature rejection types.
    #[cfg(all(
        debug_assertions,
        feature = "ed25519-native",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ))]
    if super::super::native::available() {
        assert_eq!(
            super::super::native::verify_borrowed(key, sig, msg),
            Ed25519Sha512::verify_uncached_with_strict_key(msg, sig, key),
            "native admission key={key:02x?} sig={sig:02x?}"
        );
    }

    // The strict key relation, typed, through every key entrypoint.
    let reference_key = baseline_key(key);
    assert_eq!(
        Ed25519Sha512::parse_public_key_uncached(key).map(|k| *k.as_bytes()),
        reference_key.map(|k| k.to_bytes()),
        "key relation key={key:02x?}"
    );
    assert_eq!(
        Ed25519Sha512::parse_public_key(key).map(|k| k.to_bytes()),
        reference_key
            .map(|k| k.to_bytes())
            .map_err(KeyRejection::into_parse_error),
        "cached key parse key={key:02x?}"
    );
    if let Ok(fixed) = <&[u8; 32]>::try_from(key) {
        assert_eq!(ed25519_public_key_is_valid(fixed), reference_key.is_ok());
    }

    // The strict signature parser.
    assert_eq!(
        Ed25519Sha512::parse_signature(sig).map(|s| s.to_bytes()),
        baseline_parse_signature(sig).map(|s| s.to_bytes()),
        "signature parse sig={sig:02x?}"
    );

    // Construct a raw envelope here so malformed keys actually reach admission.
    let envelope = PublicKey(PublicKeyCompact::new(Algorithm::Ed25519, key));
    let proof = Signature::from_bytes(sig);
    assert_eq!(
        crate::verify_signature_for_admission(&proof, &envelope, msg),
        expected,
        "admission key={key:02x?} sig={sig:02x?} msg={msg:02x?}"
    );
    if let (Ok(key), Ok(sig)) = (key.try_into(), sig.try_into()) {
        let fixed = crate::test_allocations::without_allocations(|| {
            crate::verify_ed25519_signature_borrowed(key, sig, msg)
        })
        .map_err(crate::SignatureVerificationError::into_error);
        assert_eq!(
            fixed, expected,
            "fixed admission key={key:02x?} sig={sig:02x?}"
        );
    }

    // Only an admitted prime-order A can enter single verification. Exercise
    // both cache states against the complete original per-signature relation.
    if let Ok(reference_key) = baseline_key(key) {
        let parsed = Ed25519Sha512::parse_public_key_uncached(key).expect("strict key");
        reset_verify_ok_cache_for_tests();
        let reference = baseline_verify(msg, sig, &reference_key);
        for round in 0..2 {
            assert_eq!(parsed.verify(msg, sig), reference, "ordinary round {round}");
        }
    }

    // The ordinary facade over the envelope, cold and then possibly cached.
    reset_verify_ok_cache_for_tests();
    for round in 0..2 {
        let ordinary = proof.verify(&envelope, msg);
        if key.len() == 32 && sig.len() == 64 {
            assert_eq!(
                ordinary, expected,
                "ordinary facade round {round} key={key:02x?} sig={sig:02x?} msg={msg:02x?}"
            );
        } else {
            // The ordinary facade has its own diagnostics for wrong lengths.
            assert_eq!(ordinary.is_ok(), expected.is_ok());
        }
    }

    // The singleton batch, uncached.
    reset_verify_ok_cache_for_tests();
    let reference_batch = reference_key
        .map_err(|_| Error::BadSignature)
        .and_then(|vk| baseline_batch(&[msg], &[sig], &[vk]));
    assert_eq!(
        crate::ed25519_verify_batch_deterministic(&[msg], &[sig], &[key]),
        reference_batch,
        "raw singleton batch key={key:02x?} sig={sig:02x?} msg={msg:02x?}"
    );
    assert_eq!(reference_batch.is_ok(), expected.is_ok());
    expected.is_ok()
}

// ------------------------------------------------------------------ construction

fn challenge(r: &[u8; 32], a: &[u8; 32], msg: &[u8]) -> Scalar {
    let digest = Sha512::new()
        .chain_update(r)
        .chain_update(a)
        .chain_update(msg)
        .finalize();
    Scalar::from_bytes_mod_order_wide(&digest.into())
}

fn signature_bytes(r: &[u8; 32], s: &Scalar) -> [u8; 64] {
    let mut out = [0; 64];
    out[..32].copy_from_slice(r);
    out[32..].copy_from_slice(s.as_bytes());
    out
}

/// A key `[a]B + key_torsion` and a signature with `R = [r]B + T_R` whose
/// cofactorless equation `R = [s]B - [k]A` holds exactly: the nonce and `T_R`
/// are searched until `T_R = -[k] key_torsion`.
fn equation_satisfying(
    a: Scalar,
    key_torsion: EdwardsPoint,
    msg: &[u8],
    first_nonce: u64,
) -> ([u8; 32], [u8; 64], EdwardsPoint) {
    let key_point = ED25519_BASEPOINT_POINT * a + key_torsion;
    let key = key_point.compress().to_bytes();
    for nonce in first_nonce.. {
        let r = Scalar::from(nonce);
        for r_torsion in EIGHT_TORSION {
            let r_point = ED25519_BASEPOINT_POINT * r + r_torsion;
            let r_bytes = r_point.compress().to_bytes();
            let k = challenge(&r_bytes, &key, msg);
            let s = r + k * a;
            if ED25519_BASEPOINT_POINT * s - key_point * k == r_point {
                return (key, signature_bytes(&r_bytes, &s), r_point);
            }
        }
    }
    unreachable!("the nonce range is unbounded")
}

/// Every encoding whose canonicality or order is at a boundary of the relations.
fn boundary_encodings() -> Vec<[u8; 32]> {
    let mut out = Vec::new();
    // All 19 out-of-range y coordinates and y = p - 1, with both sign bits.
    for low in 0xec..=0xff_u8 {
        let mut y = [0xff; 32];
        y[0] = low;
        y[31] = 0x7f;
        out.push(y);
        y[31] = 0xff;
        out.push(y);
    }
    // y = 0 ..= 18 (the reductions of the out-of-range values), both sign bits.
    for low in 0..=18_u8 {
        let mut y = [0; 32];
        y[0] = low;
        out.push(y);
        y[31] = 0x80;
        out.push(y);
    }
    // Every torsion point and a mixed-order point per torsion class, both sign bits.
    for torsion in EIGHT_TORSION {
        for point in [torsion, ED25519_BASEPOINT_POINT + torsion] {
            let mut bytes = point.compress().to_bytes();
            out.push(bytes);
            bytes[31] ^= 0x80;
            out.push(bytes);
        }
    }
    out
}

// ------------------------------------------------------------------ vectors

/// Include the native release kernel in debug differential coverage when available.
fn strict_group_row(key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let strict = Ed25519Sha512::verify_uncached_with_strict_key(message, signature, key);
    #[cfg(all(
        debug_assertions,
        feature = "ed25519-native",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ))]
    if super::super::native::available() {
        assert_eq!(
            super::super::native::verify_borrowed(key, signature, message),
            strict
        );
    }
    assert_eq!(
        strict.is_ok(),
        baseline_admission(key, message, signature).is_ok()
    );
    strict.is_ok()
}

/// Vary both the inversion boundaries and the table shape for the same signed
/// inputs. Compare every slot, including stale destinations on failed rows.
#[test]
fn grouped_evidence_matches_strict_admission_across_run_shapes() {
    let signer = SigningKey::from_bytes(&[81; 32]);
    let public = signer.verifying_key().to_bytes();
    let key = crate::ed25519_parse_public_key(&public).unwrap();
    let messages: Vec<_> = (0..=255_u8).map(|i| [i; 32]).collect();
    let mut signatures: Vec<_> = messages.iter().map(|m| signer.sign(m).to_bytes()).collect();
    let seed = key
        .verify_equation_for_evidence(&messages[0], &signatures[0])
        .unwrap();
    // Every invalid public key must be refused before table construction.
    // Exercise the same encodings as commitments interspersed with valid rows.
    for (i, encoding) in boundary_encodings().into_iter().enumerate() {
        let valid = baseline_key(&encoding).is_ok();
        assert_eq!(crate::ed25519_parse_public_key(&encoding).is_ok(), valid);
        if !valid {
            assert!(!strict_group_row(&encoding, &messages[0], &signatures[0]));
        }
        signatures[2 * i + 1][..32].copy_from_slice(&encoding);
    }
    signatures[0][32..].copy_from_slice(&ORDER);
    signatures[16][32] ^= 1;
    signatures.swap(62, 64);
    signatures[128][31] ^= 0x80;
    let expected: Vec<_> = messages
        .iter()
        .zip(&signatures)
        .map(|(m, s)| strict_group_row(&public, m, s))
        .collect();
    for width in [1, 7, 8, 15, 16, 33, 63, 64, 65, 127, 156, 256] {
        let mut slots = vec![Some(seed); messages.len()];
        for ((ms, ss), out) in messages
            .chunks(width)
            .zip(signatures.chunks(width))
            .zip(slots.chunks_mut(width))
        {
            key.verify_equations_for_evidence(
                out.iter_mut()
                    .enumerate()
                    .map(|(i, slot)| (ms[i].as_slice(), ss[i].as_slice(), slot)),
            );
        }
        for (i, proof) in slots.iter().enumerate() {
            assert_eq!(proof.is_some(), expected[i], "width={width}, row={i}");
            if let Some(proof) = proof {
                assert!(proof.matches(&messages[i], &signatures[i], &key));
            }
        }
    }
}

/// A = B makes the folded correction zero. Only the first row is valid.
/// The identity satisfies the point equation and the mixed point satisfies
/// its cofactored form, neither of which suffices for strict acceptance.
#[test]
fn grouped_evidence_requires_nonidentity_and_uncofactored_equality() {
    let message = [17; 32];
    let base = ED25519_BASEPOINT_POINT.compress().to_bytes();
    let key = crate::ed25519_parse_public_key(&base).unwrap();
    let identity = EIGHT_TORSION[0].compress().to_bytes();
    let mixed = (ED25519_BASEPOINT_POINT + EIGHT_TORSION[1])
        .compress()
        .to_bytes();
    let signatures = [
        signature_bytes(&base, &(Scalar::ONE + challenge(&base, &base, &message))),
        signature_bytes(&identity, &challenge(&identity, &base, &message)),
        signature_bytes(&mixed, &(Scalar::ONE + challenge(&mixed, &base, &message))),
    ];
    let expected = signatures.map(|s| strict_group_row(&base, &message, &s));
    assert_eq!(expected, [true, false, false]);
    for count in [3, 8, 16, 63, 64, 65, 157] {
        let mut slots = vec![None; count];
        key.verify_equations_for_evidence(
            slots
                .iter_mut()
                .enumerate()
                .map(|(i, slot)| (message.as_slice(), signatures[i % 3].as_slice(), slot)),
        );
        for (i, proof) in slots.iter().enumerate() {
            assert_eq!(proof.is_some(), expected[i % 3], "count={count}, row={i}");
        }
    }
}

#[test]
fn fixed_signature_vectors() {
    // RFC 8032 section 7.1, tests 1, 2 and 3, and the iroha_crypto Ed25519 known answer.
    let cases: &[(&[u8; 32], &[u8], &[u8; 64])] = &[
        (
            &hex!("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"),
            &[],
            &hex!(
                "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155
                5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
            ),
        ),
        (
            &hex!("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"),
            &hex!("72"),
            &hex!(
                "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da
                085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"
            ),
        ),
        (
            &hex!("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"),
            &hex!("af82"),
            &hex!(
                "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac
                18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a"
            ),
        ),
        (
            &hex!("27c96646f2d4632d4fc241f84cbc427fbc3ecaa95becba55088d6c7b81fc5bbf"),
            b"This is a dummy message for use with tests",
            &hex!(
                "451b5b8e8725321541954997781de51f4142e4a56bab68d24f6a6b92615de5ee
                fb74134138315859a32c7cf5fe5a488bc545e2e08e5eedfd1fb10188d532d808"
            ),
        ),
    ];
    for &(key, msg, sig) in cases {
        assert!(check(key, msg, sig));
    }

    // Fixed bytes of the phone-control tests' identity-R control.
    // The signer owns the key and the cofactorless equation holds.
    let key = hex!("8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c");
    let sig = hex!(
        "0100000000000000000000000000000000000000000000000000000000000000
                    66ac50f921f3908d24b0ed4b1926d0821d4356bf95872dcc9367980023f78005"
    );
    ed25519_dalek::Verifier::verify(
        &VerifyingKey::from_bytes(&key).unwrap(),
        b"provider message",
        &DalekSignature::from_bytes(&sig),
    )
    .unwrap();
    assert!(!check(&key, b"provider message", &sig));

    // The SDK strict-policy regression from javascript/iroha_js/test/crypto.test.js.
    let key = hex!("48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd");
    let message = hex!("e249bef6c1b5202881c8996347ee0e7c5a65aa8078c5d7848d004781b0cf79e3");
    let sig = hex!(
        "88fc2ecb6b72920cf6476056977d8dde846c8fc3b180ea9dc3973a1d0f2d0fb3
                    eda13e150fc47692e90dd4a773d83dfaf454c7d0de9af8e68c5fbbd503f6a10c"
    );
    let signature = DalekSignature::from_bytes(&sig);
    let public = CompressedEdwardsY(key).decompress().unwrap();
    let signature_point = CompressedEdwardsY(*signature.r_bytes())
        .decompress()
        .unwrap();
    let challenge = Scalar::from_bytes_mod_order_wide(
        &Sha512::new()
            .chain_update(signature.r_bytes())
            .chain_update(key)
            .chain_update(message)
            .finalize()
            .into(),
    );
    let scalar =
        Option::<Scalar>::from(Scalar::from_canonical_bytes(*signature.s_bytes())).unwrap();
    let residual = EdwardsPoint::vartime_double_scalar_mul_basepoint(&challenge, &-public, &scalar)
        - signature_point;
    assert!(!residual.is_identity());
    assert!(residual.mul_by_cofactor().is_identity());
    assert!(!check(&key, &message, &sig));
}

#[cfg(feature = "json")]
#[test]
fn all_shared_public_key_admission_vectors() {
    let fixtures: norito::json::Value = norito::json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/crypto/ed25519_public_key_admission_v1.json"
    )))
    .unwrap();
    let message = b"shared public key fixture";
    let signature = SigningKey::from_bytes(&[0; 32]).sign(message).to_bytes();
    let vectors = fixtures["vectors"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for case in vectors {
        let key = hex::decode(case["key_hex"].as_str().unwrap()).unwrap();
        assert_eq!(
            check(&key, message, &signature),
            case["valid"].as_bool().unwrap(),
            "{}",
            case["name"].as_str().unwrap()
        );
    }
}

#[test]
fn zip215_small_order_vectors() {
    // The 14 x 14 low-order corpus in ed25519-zebra 4.2.0's tests/small_order.rs.
    // ZIP-215 accepts these Zcash vectors under the cofactored equation.
    let mut encodings = EIGHT_TORSION.map(|p| p.compress().to_bytes()).to_vec();
    let mut negative_zero_identity = [0; 32];
    negative_zero_identity[0] = 1;
    negative_zero_identity[31] = 0x80;
    encodings.push(negative_zero_identity);
    let mut negative_zero_minus_one = [0xff; 32];
    negative_zero_minus_one[0] = 0xec;
    encodings.push(negative_zero_minus_one);
    for low in [0xed, 0xee] {
        for high in [0x7f, 0xff] {
            let mut noncanonical = [0xff; 32];
            noncanonical[0] = low;
            noncanonical[31] = high;
            encodings.push(noncanonical);
        }
    }
    assert_eq!(encodings.len(), 14);
    for r in &encodings {
        assert!(
            CompressedEdwardsY(*r)
                .decompress()
                .unwrap()
                .is_small_order()
        );
        let mut signature = [0; 64];
        signature[..32].copy_from_slice(r);
        for key in &encodings {
            assert!(!check(key, b"Zcash", &signature));
        }
    }
}

#[test]
fn constructed_key_r_scalar_and_length_boundaries() {
    let signer = SigningKey::from_bytes(&[37; 32]);
    let key = signer.verifying_key().to_bytes();
    let msg = b"point and scalar boundaries";
    let sig = signer.sign(msg).to_bytes();
    assert!(check(&key, msg, &sig));
    for bytes in boundary_encodings() {
        assert!(!check(&bytes, msg, &sig));
        let mut bad = sig;
        bad[..32].copy_from_slice(&bytes);
        assert!(!check(&key, msg, &bad));
    }

    // A valid signature's S + L represents the same scalar modulo L, but the wire
    // encoding is noncanonical. Also exercise the exact boundaries separately.
    let mut lifted = sig;
    let mut carry = 0u16;
    for (byte, addend) in lifted[32..].iter_mut().zip(ORDER) {
        let sum = u16::from(*byte) + u16::from(addend) + carry;
        *byte = sum.to_le_bytes()[0];
        carry = sum >> 8;
    }
    assert_eq!(carry, 0);
    assert!(!check(&key, msg, &lifted));
    let mut above = ORDER;
    above[0] += 1;
    let mut top_bits = sig;
    top_bits[63] |= 0xe0;
    assert!(!check(&key, msg, &top_bits));
    for scalar in [[0; 32], (-Scalar::ONE).to_bytes(), ORDER, above, [0xff; 32]] {
        let mut altered = sig;
        altered[32..].copy_from_slice(&scalar);
        assert!(!check(&key, msg, &altered));
    }
    for size in [0, 1, 31, 33, 63] {
        assert!(!check(&vec![7; size], msg, &sig));
    }
    for size in [0, 1, 32, 63, 65, 128] {
        assert!(!check(&key, msg, &vec![7; size]));
    }
}

/// Vectors that satisfy the verification equation and are rejected only by a
/// strict check, so dropping or weakening any one of them changes a verdict.
#[test]
fn equation_satisfying_edge_vectors_keep_their_verdicts() {
    let a = Scalar::from(0x1234_5678_9abc_u64);
    for (index, torsion) in EIGHT_TORSION.into_iter().enumerate() {
        for round in 0..4_u8 {
            let msg = [round, u8::try_from(index).expect("index fits"), 0x5a];

            // Mixed-order (or, for the identity torsion, strict) key with the
            // cofactorless equation holding exactly; R carries -[k]T.
            let (key, sig, r_point) = equation_satisfying(a, torsion, &msg, 1);
            let loose = VerifyingKey::from_bytes(&key).expect("decompresses");
            assert!(
                loose
                    .verify_strict(&msg, &DalekSignature::from_bytes(&sig))
                    .is_ok()
            );
            let strict_key = torsion.is_identity();
            assert_eq!(check(&key, &msg, &sig), strict_key);
            // The ordinary verifier with the loose key accepts exactly when R is
            // torsion-free, which with a mixed-order key needs [k]T = 0.
            assert_eq!(
                baseline_verify(&msg, &sig, &loose).is_ok(),
                r_point.is_torsion_free()
            );

            // Small-order key with the equation holding.
            let (key, sig, _) = equation_satisfying(Scalar::ZERO, torsion, &msg, 1);
            assert!(!check(&key, &msg, &sig));

            // Strict key with R moved off the subgroup by T: only the cofactored
            // equation holds (low-order residue).
            let (key, mut sig, r_point) = equation_satisfying(a, EdwardsPoint::default(), &msg, 1);
            sig[..32].copy_from_slice((r_point + torsion).compress().as_bytes());
            assert_eq!(check(&key, &msg, &sig), torsion.is_identity());

            // Strict key and small-order R with s = [k]a, so [s]B - [k]A = O: the
            // equation holds for R = O, under either identity encoding.
            let key_bytes = (ED25519_BASEPOINT_POINT * a).compress().to_bytes();
            let mut negative_zero = [0; 32];
            negative_zero[0] = 1;
            negative_zero[31] = 0x80;
            for r_bytes in [torsion.compress().to_bytes(), negative_zero] {
                let k = challenge(&r_bytes, &key_bytes, &msg);
                let sig = signature_bytes(&r_bytes, &(k * a));
                assert!(!check(&key_bytes, &msg, &sig));
            }
        }
    }
}

/// A mixed-order key whose challenge kills its torsion yields a torsion-free R:
/// the ordinary verifier with a ZIP-215 key accepts it, admission rejects the key.
#[test]
fn mixed_order_key_with_torsion_free_r_matches_reference() {
    let a = Scalar::from(0x0fed_cba9_u64);
    let torsion = EIGHT_TORSION[2];
    let key_point = ED25519_BASEPOINT_POINT * a + torsion;
    let key = key_point.compress().to_bytes();
    let mut found = 0;
    for counter in 0_u32..512 {
        let msg = counter.to_le_bytes();
        let r = Scalar::from(u64::from(counter) + 3);
        let r_bytes = (ED25519_BASEPOINT_POINT * r).compress().to_bytes();
        let k = challenge(&r_bytes, &key, &msg);
        if !(torsion * k).is_identity() {
            continue;
        }
        let sig = signature_bytes(&r_bytes, &(r + k * a));
        let loose = VerifyingKey::from_bytes(&key).expect("decompresses");
        assert!(baseline_verify(&msg, &sig, &loose).is_ok());
        assert!(Ed25519Sha512::parse_public_key_uncached(&key).is_err());
        assert!(!check(&key, &msg, &sig));
        found += 1;
    }
    assert!(found > 16, "the corpus must contain such vectors");
}

#[test]
fn point_predicates_match_dalek_on_random_points() {
    let mut rng = rand_chacha::ChaCha20Rng::from_seed([0x9b; 32]);
    let mut accepted = 0_usize;
    for index in 0..4096 {
        let mut wide = [0; 64];
        rng.fill_bytes(&mut wide);
        let point = ED25519_BASEPOINT_POINT * Scalar::from_bytes_mod_order_wide(&wide)
            + EIGHT_TORSION[index % 8];
        let mut bytes = point.compress().to_bytes();
        if index % 3 == 0 {
            bytes[31] ^= 0x80;
        }
        let mut random = [0; 32];
        rng.fill_bytes(&mut random);
        for candidate in [bytes, random] {
            let reference = baseline_key(&candidate).map(|k| k.to_bytes());
            let actual =
                Ed25519Sha512::parse_public_key_uncached(&candidate).map(|k| *k.as_bytes());
            assert_eq!(actual, reference, "key {candidate:02x?}");
            accepted += usize::from(actual.is_ok());
            let mut sig = [0; 64];
            sig[..32].copy_from_slice(&candidate);
            assert_eq!(
                Ed25519Sha512::parse_signature(&sig).is_ok(),
                baseline_strict_r(&sig).is_ok(),
                "R {candidate:02x?}"
            );
        }
    }
    assert!(accepted > 400, "the corpus must contain accepted keys");
}

#[test]
fn seeded_signature_differential() {
    let mut rng = rand_chacha::ChaCha20Rng::from_seed([0x6d; 32]);
    for index in 0..4096 {
        let mut seed = [0; 32];
        let mut message = [0; 129];
        let mut random_signature = [0; 64];
        rng.fill_bytes(&mut seed);
        rng.fill_bytes(&mut message);
        rng.fill_bytes(&mut random_signature);
        let msg = &message[..[0, 1, 31, 32, 33, 63, 64, 127, 128][index % 9]];
        let signer = SigningKey::from_bytes(&seed);
        let key = signer.verifying_key().to_bytes();
        let sig = signer.sign(msg).to_bytes();
        assert!(check(&key, msg, &sig), "seeded case {index}");
        let bit = 1 << (random_signature[1] % 8);
        let offset = usize::from(random_signature[0] % 32);
        let mut mutated = sig;
        mutated[offset] ^= bit;
        assert!(!check(&key, msg, &mutated));
        mutated = sig;
        mutated[32 + offset] ^= bit;
        assert!(!check(&key, msg, &mutated));
        let mut mutated_key = key;
        mutated_key[offset] ^= bit;
        assert!(!check(&mutated_key, msg, &sig));
        assert!(!check(&key, &message[..=msg.len()], &sig));
        assert!(!check(&key, msg, &random_signature));
        assert!(!check(&seed, msg, &random_signature));
        // R moved by a torsion point and the key moved by a torsion point.
        let torsion = EIGHT_TORSION[1 + index % 7];
        let r_point = CompressedEdwardsY(sig[..32].try_into().expect("R"))
            .decompress()
            .expect("valid R");
        let mut moved_r = sig;
        moved_r[..32].copy_from_slice((r_point + torsion).compress().as_bytes());
        assert!(!check(&key, msg, &moved_r));
        let key_point = CompressedEdwardsY(key).decompress().expect("valid key");
        let moved_key = (key_point + torsion).compress().to_bytes();
        assert!(!check(&moved_key, msg, &sig));
    }
}

#[test]
fn batch_matches_baseline_with_cold_and_warm_members() {
    reset_verify_ok_cache_for_tests();
    let msg = [11; 32];
    for i in 1..=64u8 {
        let signers = [
            SigningKey::from_bytes(&[i; 32]),
            SigningKey::from_bytes(&[i + 64; 32]),
        ];
        let keys = signers.each_ref().map(|k| k.verifying_key().to_bytes());
        let signatures = signers.each_ref().map(|k| k.sign(&msg).to_bytes());
        let messages = [msg.as_slice(); 2];
        let key_refs = keys.each_ref().map(<[u8; 32]>::as_slice);
        // Both tuples are cold on first use. Valid batches populate the cache,
        // then each malformed tuple must be checked alongside a cached member.
        for mutation in [None, Some(0), Some(1)] {
            let mut tested = signatures;
            if let Some(pos) = mutation {
                tested[pos][usize::from(i) % 64] ^= 1;
            }
            let signature_refs = tested.each_ref().map(<[u8; 64]>::as_slice);
            let expected =
                (0..2).all(|pos| baseline_admission(&keys[pos], &msg, &tested[pos]).is_ok());
            assert_eq!(expected, mutation.is_none());
            reset_batch_cache_counters_for_tests();
            assert_eq!(
                crate::ed25519_verify_batch_deterministic(&messages, &signature_refs, &key_refs)
                    .is_ok(),
                expected,
                "batch {i}, changed member {mutation:?}"
            );
            if mutation.is_none() {
                assert_eq!(signature_parse_calls_for_tests(), 2);
                assert_eq!(uncached_batch_verify_calls_for_tests(), 1);
            }
        }
    }
}

/// Cold 64-member batches with one member replaced by each edge class must
/// return the reference batch verdict.
#[test]
fn cold_batches_of_64_match_baseline_for_every_edge_class() {
    let a = Scalar::from(0x5151_u64);
    let mut rng = rand_chacha::ChaCha20Rng::from_seed([0x2c; 32]);
    let mut members = Vec::new();
    for _ in 0..64 {
        let mut seed = [0; 32];
        let mut msg = [0; 32];
        rng.fill_bytes(&mut seed);
        rng.fill_bytes(&mut msg);
        let signer = SigningKey::from_bytes(&seed);
        members.push((
            signer.verifying_key().to_bytes(),
            msg,
            signer.sign(&msg).to_bytes(),
        ));
    }
    let mut replacements = Vec::new();
    for torsion in EIGHT_TORSION {
        let msg = [0x77; 32];
        let (key, mut sig, r_point) = equation_satisfying(a, EdwardsPoint::default(), &msg, 9);
        sig[..32].copy_from_slice((r_point + torsion).compress().as_bytes());
        replacements.push((key, msg, sig));
        let mut lifted = sig;
        lifted[..32].copy_from_slice(r_point.compress().as_bytes());
        let mut carry = 0u16;
        for (byte, addend) in lifted[32..].iter_mut().zip(ORDER) {
            let sum = u16::from(*byte) + u16::from(addend) + carry;
            *byte = sum.to_le_bytes()[0];
            carry = sum >> 8;
        }
        replacements.push((key, msg, lifted));
        let mut small_r = sig;
        small_r[..32].copy_from_slice(&torsion.compress().to_bytes());
        replacements.push((key, msg, small_r));
    }
    for (position, replacement) in replacements.into_iter().enumerate() {
        let mut batch = members.clone();
        batch[position % 64] = replacement;
        let messages: Vec<&[u8]> = batch.iter().map(|m| m.1.as_slice()).collect();
        let signatures: Vec<&[u8]> = batch.iter().map(|m| m.2.as_slice()).collect();
        let raw_keys: Vec<&[u8]> = batch.iter().map(|m| m.0.as_slice()).collect();
        let keys: Vec<VerifyingKey> = batch
            .iter()
            .map(|m| baseline_key(&m.0).expect("strict member key"))
            .collect();
        let parsed: Vec<crate::Ed25519ParsedPublicKey> = batch
            .iter()
            .map(|m| crate::ed25519_parse_public_key(&m.0).expect("strict member key"))
            .collect();
        let reference = baseline_batch(&messages, &signatures, &keys);
        reset_verify_ok_cache_for_tests();
        assert_eq!(
            crate::ed25519_verify_batch_deterministic(&messages, &signatures, &raw_keys),
            reference,
            "raw batch, replacement {position}"
        );
        reset_verify_ok_cache_for_tests();
        assert_eq!(
            crate::ed25519_verify_batch_preparsed_deterministic(&messages, &signatures, &parsed),
            reference,
            "preparsed batch, replacement {position}"
        );
    }
    let messages: Vec<&[u8]> = members.iter().map(|m| m.1.as_slice()).collect();
    let signatures: Vec<&[u8]> = members.iter().map(|m| m.2.as_slice()).collect();
    let raw_keys: Vec<&[u8]> = members.iter().map(|m| m.0.as_slice()).collect();
    reset_verify_ok_cache_for_tests();
    assert_eq!(
        crate::ed25519_verify_batch_deterministic(&messages, &signatures, &raw_keys),
        Ok(())
    );
}
