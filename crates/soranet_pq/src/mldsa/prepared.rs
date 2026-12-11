//! Caller-owned ML-DSA precomputation for repeated verification under one public key.

use super::{
    ML_DSA_CONTEXT_MAX_LEN, MlDsaError, MlDsaSuite,
    backend::shake256_into,
    mldsa_primitives::{PolyVec, T1_PACKED_BYTES, matrix_expand, unpack_t1_shifted, vec_ntt},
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

pub(super) struct PreparedKey<const K: usize, const L: usize> {
    pub(super) matrix: [PolyVec<L>; K],
    pub(super) t1_hat: PolyVec<K>,
    pub(super) tr: [u8; 64],
}

impl<const K: usize, const L: usize> PreparedKey<K, L> {
    fn from_validated(public_key: &[u8]) -> Box<Self> {
        let (rho, encoded_t1) = public_key
            .split_first_chunk::<32>()
            .expect("validated public key contains rho");
        let mut t1_hat = PolyVec {
            polys: core::array::from_fn(|row| {
                let start = row * T1_PACKED_BYTES;
                unpack_t1_shifted(&encoded_t1[start..start + T1_PACKED_BYTES])
            }),
        };
        vec_ntt(&mut t1_hat);
        let mut tr = [0; 64];
        shake256_into(&mut tr, &[public_key]);
        Box::new(Self {
            matrix: matrix_expand(rho),
            t1_hat,
            tr,
        })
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
