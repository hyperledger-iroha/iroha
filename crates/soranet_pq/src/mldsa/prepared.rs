//! Caller-owned ML-DSA precomputation for repeated verification under one public key.

use core::mem::ManuallyDrop;

#[cfg(all(feature = "simd", target_arch = "aarch64"))]
use super::mldsa_primitives::matrix_pair;

use super::{
    ML_DSA_CONTEXT_MAX_LEN, MlDsaError, MlDsaSuite,
    backend::{mldsa44, mldsa65, mldsa87, shake256_into},
    mldsa_primitives::{
        PolyVec, T1_PACKED_BYTES, matrix_expand_into, verification_order, verification_t1,
    },
    verifier,
};

/// A validated ML-DSA public key with its matrix, transformed public vector and hash.
///
/// Preparation allocates 20,544, 36,928 or 65,600 bytes for ML-DSA-44, -65 or -87,
/// respectively. The caller controls the lifetime of this allocation and can share
/// the immutable prepared key across threads.
pub struct MlDsaPreparedVerifyingKey(Prepared);

impl core::fmt::Debug for MlDsaPreparedVerifyingKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MlDsaPreparedVerifyingKey")
            .field("suite", &self.suite())
            .finish_non_exhaustive()
    }
}

enum Prepared {
    MlDsa44(Box<PreparedKey<4, 4>>),
    MlDsa65(Box<PreparedKey<6, 5>>),
    MlDsa87(Box<PreparedKey<8, 7>>),
}

// These two arrays contain only deterministic functions of the public key.
// Skip Poly's volatile wipe, as in one-shot verification. Neither array
// owns resources. The enclosing Box still frees the whole allocation.
pub(super) struct PreparedKey<const K: usize, const L: usize> {
    pub(super) matrix: ManuallyDrop<[PolyVec<L>; K]>,
    // Carries the scale paired with verification_challenge, just as in one-shot checks.
    pub(super) t1_hat: ManuallyDrop<PolyVec<K>>,
    pub(super) tr: [u8; 64],
}

impl<const K: usize, const L: usize> PreparedKey<K, L> {
    fn from_validated(public_key: &[u8]) -> Box<Self> {
        let (rho, encoded_t1) = public_key
            .split_first_chunk::<32>()
            .expect("validated public key contains rho");
        // Allocate the entire matrix directly in its final location. In the
        // largest suite the matrix alone would take 56 KiB of worker stack.
        // SAFETY: PreparedKey consists solely of arrays of i32 polynomial
        // coefficients and u8 digest bytes. Zero is valid for every field.
        let mut key = unsafe { Box::<Self>::new_zeroed().assume_init() };
        let Self { matrix, t1_hat, tr } = &mut *key;
        for (poly, bytes) in t1_hat
            .polys
            .iter_mut()
            .zip(encoded_t1.as_chunks::<T1_PACKED_BYTES>().0)
        {
            verification_t1(bytes, poly);
        }

        *tr = Self::expand_and_hash(rho, public_key, matrix);
        // Â is sampled directly in the NTT domain. Match ẑ once here
        // so later verifications can consume the stored rows unchanged.
        for row in matrix.iter_mut() {
            for poly in &mut row.polys {
                verification_order(poly);
            }
        }
        key
    }

    fn expand_and_hash(
        rho: &[u8; 32],
        public_key: &[u8],
        matrix: &mut [PolyVec<L>; K],
    ) -> [u8; 64] {
        #[cfg(all(feature = "simd", target_arch = "aarch64"))]
        if matrix_pair::has_sha3() {
            return matrix_pair::prepare_matrix(rho, public_key, matrix);
        }
        let mut hash = [0; 64];
        shake256_into(&mut hash, &[public_key]);
        matrix_expand_into(rho, matrix);
        hash
    }
}

impl MlDsaPreparedVerifyingKey {
    /// Validate the public key and compute the suite-specific FIPS 204 verification values.
    ///
    /// # Errors
    /// Returns the public-key admission error for an incorrect length or all-zero material.
    pub fn new(suite: MlDsaSuite, public_key: &[u8]) -> Result<Self, MlDsaError> {
        suite.validate_public_key(public_key)?;
        Ok(Self(match suite {
            MlDsaSuite::MlDsa44 => Prepared::MlDsa44(PreparedKey::from_validated(public_key)),
            MlDsaSuite::MlDsa65 => Prepared::MlDsa65(PreparedKey::from_validated(public_key)),
            MlDsaSuite::MlDsa87 => Prepared::MlDsa87(PreparedKey::from_validated(public_key)),
        }))
    }

    /// Return the parameter set used to prepare this key.
    #[must_use]
    pub const fn suite(&self) -> MlDsaSuite {
        match self.0 {
            Prepared::MlDsa44(_) => MlDsaSuite::MlDsa44,
            Prepared::MlDsa65(_) => MlDsaSuite::MlDsa65,
            Prepared::MlDsa87(_) => MlDsaSuite::MlDsa87,
        }
    }

    /// Verify a detached signature over a message with the supplied FIPS 204 context.
    ///
    /// # Errors
    /// Returns the same context, signature-admission and verification errors as
    /// [`super::verify_mldsa`] for this public key.
    pub fn verify(
        &self,
        context: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), MlDsaError> {
        if context.len() > ML_DSA_CONTEXT_MAX_LEN {
            return Err(MlDsaError::ContextTooLong { len: context.len() });
        }
        self.suite().validate_signature(signature)?;
        match &self.0 {
            Prepared::MlDsa44(key) => verifier::verify44_prepared(key, signature, message, context),
            Prepared::MlDsa65(key) => verifier::verify65_prepared(key, signature, message, context),
            Prepared::MlDsa87(key) => verifier::verify87_prepared(key, signature, message, context),
        }
        .map_err(|_| MlDsaError::VerificationFailed)
    }

    /// Verify two independent detached signatures with an empty context.
    /// Both keys must use the same parameter set. They may refer to the
    /// same prepared key. Each index binds its own message and signature.
    ///
    /// # Errors
    /// Returns [`MlDsaError::VerificationFailed`] for different parameter sets
    /// or a failed signature equation. For matching parameter sets, both
    /// signature envelopes are checked in input order before either equation.
    pub fn verify_pair(
        keys: [&Self; 2],
        messages: [&[u8]; 2],
        signatures: [&[u8]; 2],
    ) -> Result<(), MlDsaError> {
        let suite = keys[0].suite();
        if suite != keys[1].suite() {
            return Err(MlDsaError::VerificationFailed);
        }
        for signature in signatures {
            suite.validate_signature(signature)?;
        }
        match (&keys[0].0, &keys[1].0) {
            (Prepared::MlDsa44(a), Prepared::MlDsa44(b)) => {
                mldsa44::VERIFIER.verify_prepared_pair([a, b], messages, signatures)
            }
            (Prepared::MlDsa65(a), Prepared::MlDsa65(b)) => {
                mldsa65::VERIFIER.verify_prepared_pair([a, b], messages, signatures)
            }
            (Prepared::MlDsa87(a), Prepared::MlDsa87(b)) => {
                mldsa87::VERIFIER.verify_prepared_pair([a, b], messages, signatures)
            }
            _ => unreachable!("the parameter sets match"),
        }
        .map_err(|_| MlDsaError::VerificationFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        HedgedRngSeed, deterministic_chacha20_rng, generate_mldsa_keypair_from_fips_seed,
        sign_mldsa, verify_mldsa,
    };

    #[test]
    fn preparation_has_one_suite_sized_payload_and_applies_public_key_admission() {
        assert!(core::mem::needs_drop::<PolyVec<7>>());
        assert!(!core::mem::needs_drop::<PreparedKey<8, 7>>());
        assert_eq!(size_of::<PreparedKey<4, 4>>(), 20_544);
        assert_eq!(size_of::<PreparedKey<6, 5>>(), 36_928);
        assert_eq!(size_of::<PreparedKey<8, 7>>(), 65_600);
        for suite in [
            MlDsaSuite::MlDsa44,
            MlDsaSuite::MlDsa65,
            MlDsaSuite::MlDsa87,
        ] {
            for invalid in [
                vec![1; suite.public_key_len() - 1],
                vec![0; suite.public_key_len()],
            ] {
                let actual = MlDsaPreparedVerifyingKey::new(suite, &invalid)
                    .err()
                    .unwrap();
                let expected = suite.validate_public_key(&invalid).unwrap_err();
                assert_eq!(actual.to_string(), expected.to_string());
            }
        }
    }

    #[test]
    fn largest_prepared_key_fits_on_a_small_worker_stack() {
        let suite = MlDsaSuite::MlDsa87;
        let pair = generate_mldsa_keypair_from_fips_seed(suite, &[0x37; 32]).unwrap();
        let bytes = pair.public_key().to_vec();
        let prepared = std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(move || MlDsaPreparedVerifyingKey::new(suite, &bytes).unwrap())
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(prepared.suite(), suite);
    }

    #[test]
    fn prepared_pairs_verify_each_message_with_its_own_key_and_challenge() {
        for suite in [
            MlDsaSuite::MlDsa44,
            MlDsaSuite::MlDsa65,
            MlDsaSuite::MlDsa87,
        ] {
            let pairs = [0x51, 0x92]
                .map(|seed| generate_mldsa_keypair_from_fips_seed(suite, &[seed; 32]).unwrap());
            let prepared = pairs
                .each_ref()
                .map(|pair| MlDsaPreparedVerifyingKey::new(suite, pair.public_key()).unwrap());
            let mut rng = deterministic_chacha20_rng(
                HedgedRngSeed::from_entropy([0x83; 32]),
                b"prepared pair",
            );
            for [a, b] in [
                [32, 32],
                [0, 69],
                [69, 70],
                [1022, 1023],
                [65536, 4096],
                [32, 65536],
            ] {
                let payloads = [vec![0x41; a], vec![0x42; b]];
                let messages = payloads.each_ref().map(Vec::as_slice);
                let mut sign = |key: usize, i: usize| {
                    sign_mldsa(suite, pairs[key].secret_key(), &[], messages[i], &mut rng).unwrap()
                };
                let first = sign(0, 0);
                for second_key in [0, 1] {
                    let second = sign(second_key, 1);
                    let keys = [&prepared[0], &prepared[second_key]];
                    let signatures = [first.as_bytes(), second.as_bytes()];
                    for i in 0..2 {
                        keys[i].verify(&[], messages[i], signatures[i]).unwrap();
                    }
                    let verify = MlDsaPreparedVerifyingKey::verify_pair;
                    verify(keys, messages, signatures).unwrap();
                    assert!(matches!(
                        verify(keys, [messages[1], messages[0]], signatures),
                        Err(MlDsaError::VerificationFailed)
                    ));
                    for i in 0..2 {
                        let mut corrupt = signatures[i].to_vec();
                        corrupt[0] ^= 1;
                        let mut changed = signatures;
                        changed[i] = &corrupt;
                        assert!(matches!(
                            verify(keys, messages, changed),
                            Err(MlDsaError::VerificationFailed)
                        ));
                        if i == 0 {
                            changed[1] = &signatures[1][1..];
                            assert!(matches!(
                                verify(keys, messages, changed),
                                Err(MlDsaError::BadEncoding(_))
                            ));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn prepared_pairs_reject_mixed_suites_before_signature_decoding() {
        let keys = [MlDsaSuite::MlDsa65, MlDsaSuite::MlDsa87].map(|suite| {
            MlDsaPreparedVerifyingKey::new(suite, &vec![1; suite.public_key_len()]).unwrap()
        });
        assert!(matches!(
            MlDsaPreparedVerifyingKey::verify_pair(keys.each_ref(), [&[]; 2], [&[]; 2]),
            Err(MlDsaError::VerificationFailed)
        ));
    }

    #[test]
    fn repeated_prepared_verification_matches_one_shot_admission_and_verdicts() {
        for suite in [
            MlDsaSuite::MlDsa44,
            MlDsaSuite::MlDsa65,
            MlDsaSuite::MlDsa87,
        ] {
            let pair = generate_mldsa_keypair_from_fips_seed(suite, &[0x37; 32]).unwrap();
            let prepared = MlDsaPreparedVerifyingKey::new(suite, pair.public_key()).unwrap();
            assert_eq!(prepared.suite().public_key_len(), pair.public_key().len());
            assert!(format!("{prepared:?}").contains(&format!("{suite:?}")));
            let mut rng = deterministic_chacha20_rng(
                HedgedRngSeed::from_entropy([0x92; 32]),
                b"prepared ML-DSA verification fixtures",
            );
            let compare = |context: &[u8], message: &[u8], signature: &[u8]| {
                let expected = verify_mldsa(suite, pair.public_key(), context, message, signature);
                let actual = prepared.verify(context, message, signature);
                assert_eq!(
                    actual.map_err(|err| err.to_string()),
                    expected.map_err(|err| err.to_string()),
                );
            };
            for (context, message) in [(&[][..], &b""[..]), (&[0x43; 255][..], &b"bound"[..])] {
                let sig = sign_mldsa(suite, pair.secret_key(), context, message, &mut rng).unwrap();
                prepared.verify(context, message, sig.as_bytes()).unwrap();
                compare(context, b"changed", sig.as_bytes());
                compare(b"changed", message, sig.as_bytes());
                let mut malformed = sig.as_bytes().to_vec();
                *malformed.last_mut().unwrap() = u8::MAX;
                compare(context, message, &malformed);
            }
            compare(&[], b"", &vec![0; suite.signature_len()]);
            compare(&[], b"", &[]);
            compare(&[0xff; 256], b"", &[]);
        }
    }
}
