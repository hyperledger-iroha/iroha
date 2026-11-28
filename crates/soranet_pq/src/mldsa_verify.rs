//! FIPS 204 verification with streamed or caller-prepared public matrix entries.
use super::{
    backend::{mldsa44, mldsa65, mldsa87, shake256_into},
    mldsa_primitives::{
        PolyVec, T1_PACKED_BYTES, matrix_pointwise, pack_verified_w1, poly_challenge, poly_ntt,
        unpack_t1_shifted, unpack_z, vec_chknorm, vec_ntt, verification_matrix_product,
        w1_packed_bytes, z_packed_bytes,
    },
    prepared::PreparedKey,
};
use core::array;
use ml_dsa::Error;

pub(super) struct Parameters<const K: usize, const L: usize> {
    pub(super) tau: usize,
    pub(super) beta: i32,
    pub(super) gamma1: i32,
    pub(super) gamma2: i32,
    pub(super) omega: usize,
    pub(super) commitment_bytes: usize,
}

enum Key<'a, const K: usize, const L: usize> {
    Encoded {
        bytes: &'a [u8],
        rho: &'a [u8; 32],
        t1: &'a [[u8; T1_PACKED_BYTES]],
    },
    Prepared(&'a PreparedKey<K, L>),
}

/// Validate `HintBitUnpack` once, before the matrix expansion or any indexed access.
fn hint_rows<const K: usize>(encoded: &[u8], omega: usize) -> Option<[&[u8]; K]> {
    let (indices, ends) = encoded.split_at_checked(omega)?;
    let mut rows = [&[][..]; K];
    let mut start = 0;
    for (row, &end) in rows.iter_mut().zip(<&[u8; K]>::try_from(ends).ok()?) {
        let end = usize::from(end);
        *row = indices.get(start..end)?;
        if row.windows(2).any(|pair| pair[0] >= pair[1]) {
            return None;
        }
        start = end;
    }
    indices[start..]
        .iter()
        .all(|&byte| byte == 0)
        .then_some(rows)
}

impl<const K: usize, const L: usize> Parameters<K, L> {
    fn verify(
        &self,
        key: Key<'_, K, L>,
        signature: &[u8],
        message: &[u8],
        context: &[u8],
    ) -> Result<(), Error> {
        let context_len = u8::try_from(context.len()).map_err(|_| Error::new())?;
        let (commitment, tail) = signature
            .split_at_checked(self.commitment_bytes)
            .ok_or_else(Error::new)?;
        let z_bytes = z_packed_bytes(self.gamma1);
        let (packed_z, hints) = tail.split_at_checked(L * z_bytes).ok_or_else(Error::new)?;
        let rows = hint_rows::<K>(hints, self.omega).ok_or_else(Error::new)?;
        let mut z = PolyVec::<L> {
            polys: array::from_fn(|i| {
                unpack_z(&packed_z[i * z_bytes..(i + 1) * z_bytes], self.gamma1)
            }),
        };
        if vec_chknorm(&z, self.gamma1 - self.beta) {
            return Err(Error::new());
        }
        vec_ntt(&mut z);
        let mut challenge = poly_challenge(self.tau, commitment);
        poly_ntt(&mut challenge);

        let mut tr = [0; 64];
        let mut az = match key {
            Key::Encoded { bytes, rho, .. } => {
                shake256_into(&mut tr, &[bytes]);
                verification_matrix_product::<K, L>(rho, &z)
            }
            Key::Prepared(key) => {
                tr = key.tr;
                matrix_pointwise(&key.matrix, &z)
            }
        };
        let mut mu = [0; 64];
        shake256_into(&mut mu, &[&tr, &[0, context_len], context, message]);
        let row_bytes = w1_packed_bytes(self.gamma2);
        // FIPS 204 encodes w1 in 768, 768 and 1024 bytes for the three parameter sets.
        let mut storage = [0; 1024];
        let packed_w1 = &mut storage[..K * row_bytes];
        for (i, (output, row)) in packed_w1
            .chunks_exact_mut(row_bytes)
            .zip(&mut az.polys)
            .enumerate()
        {
            let mut expanded;
            let t1_hat = match key {
                Key::Encoded { t1, .. } => {
                    expanded = unpack_t1_shifted(&t1[i]);
                    poly_ntt(&mut expanded);
                    &expanded
                }
                Key::Prepared(key) => &key.t1_hat.polys[i],
            };
            pack_verified_w1(output, row, &challenge, t1_hat, rows[i], self.gamma2);
        }
        let mut expected = [0; 64];
        let expected = &mut expected[..self.commitment_bytes];
        shake256_into(expected, &[&mu, packed_w1]);
        if expected == commitment {
            Ok(())
        } else {
            Err(Error::new())
        }
    }
}

macro_rules! verifier {
    ($verify:ident, $prepared:ident, $params:ident, $k:literal, $l:literal) => {
        pub(super) fn $verify(
            signature: &[u8],
            message: &[u8],
            context: &[u8],
            public_key: &[u8],
        ) -> Result<(), Error> {
            let (rho, packed) = public_key.split_first_chunk().ok_or_else(Error::new)?;
            let (t1, tail) = packed.as_chunks::<T1_PACKED_BYTES>();
            if !tail.is_empty() || t1.len() != $k {
                return Err(Error::new());
            }
            $params::VERIFIER.verify(
                Key::Encoded {
                    bytes: public_key,
                    rho,
                    t1,
                },
                signature,
                message,
                context,
            )
        }
        pub(super) fn $prepared(
            key: &PreparedKey<$k, $l>,
            signature: &[u8],
            message: &[u8],
            context: &[u8],
        ) -> Result<(), Error> {
            $params::VERIFIER.verify(Key::Prepared(key), signature, message, context)
        }
    };
}
verifier!(verify44_ctx, verify44_prepared, mldsa44, 4, 4);
verifier!(verify65_ctx, verify65_prepared, mldsa65, 6, 5);
verifier!(verify87_ctx, verify87_prepared, mldsa87, 8, 7);

/// Verify a borrowed FIPS 204 ML-DSA-65 signature with an empty context.
///
/// # Errors
/// Returns a fixed verification error for malformed encodings or an invalid signature.
pub fn verify_mldsa65_detached(
    signature: &[u8],
    message: &[u8],
    public_key: &[u8],
) -> Result<(), Error> {
    verify65_ctx(signature, message, &[], public_key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        HedgedRngSeed, MlDsaSuite, deterministic_chacha20_rng,
        generate_mldsa_keypair_from_fips_seed, sign_mldsa,
    };
    #[test]
    fn canonical_sparse_hints_reject_ambiguous_rows_and_padding() {
        assert_eq!(
            hint_rows::<2>(&[0, 255, 0, 2, 3], 3),
            Some([&[0, 255][..], &[0][..]])
        );
        for invalid in [
            [2, 2, 0, 2, 2],
            [2, 1, 0, 2, 2],
            [0, 0, 0, 2, 1],
            [0, 0, 0, 0, 4],
            [0, 0, 1, 0, 0],
        ] {
            assert!(hint_rows::<2>(&invalid, 3).is_none());
        }
    }

    macro_rules! parity_test {
        ($name:ident, $suite:ident, $verify:ident) => {
            #[test]
            fn $name() {
                let suite = MlDsaSuite::$suite;
                let keypair = generate_mldsa_keypair_from_fips_seed(suite, &[0x51; 32]).unwrap();
                let other = generate_mldsa_keypair_from_fips_seed(suite, &[0x91; 32]).unwrap();
                assert_ne!(keypair.public_key(), other.public_key());
                let message = b"ML-DSA CPU dispatch parity";
                for context in [vec![], vec![0x43], vec![0x44; 255]] {
                    let mut rng = deterministic_chacha20_rng(
                        HedgedRngSeed::from_entropy([0x72; 32]),
                        b"soranet-pq:verification-dispatch-parity",
                    );
                    let signed =
                        sign_mldsa(suite, keypair.secret_key(), &context, message, &mut rng)
                            .unwrap();
                    assert!(
                        $verify(signed.as_bytes(), message, &context, keypair.public_key()).is_ok()
                    );
                    let altered_context = if context.is_empty() { &[0x43][..] } else { &[] };
                    for (input, ctx) in [
                        (&b"changed message"[..], context.as_slice()),
                        (&message[..], altered_context),
                        (&message[..], &[0x45; 256][..]),
                    ] {
                        assert!(
                            $verify(signed.as_bytes(), input, ctx, keypair.public_key()).is_err()
                        );
                    }
                    let mut corrupted = signed.as_bytes().to_vec();
                    corrupted[0] ^= 1;
                    let mut malformed_hint = signed.as_bytes().to_vec();
                    *malformed_hint.last_mut().unwrap() = u8::MAX;
                    for invalid in [
                        corrupted,
                        malformed_hint,
                        signed.as_bytes()[..signed.as_bytes().len() - 1].to_vec(),
                        vec![],
                        vec![0; suite.signature_len()],
                    ] {
                        assert!(
                            $verify(&invalid, message, &context, keypair.public_key()).is_err()
                        );
                    }
                    assert!(
                        $verify(signed.as_bytes(), message, &context, other.public_key()).is_err()
                    );
                    assert!(
                        $verify(
                            signed.as_bytes(),
                            message,
                            &context,
                            &vec![0; suite.public_key_len()]
                        )
                        .is_err()
                    );
                }
            }
        };
    }
    parity_test!(
        native_verification_binds_context_and_inputs_44,
        MlDsa44,
        verify44_ctx
    );
    parity_test!(
        native_verification_binds_context_and_inputs_65,
        MlDsa65,
        verify65_ctx
    );
    parity_test!(
        native_verification_binds_context_and_inputs_87,
        MlDsa87,
        verify87_ctx
    );
    #[test]
    fn empty_context_api_preserves_verdicts() {
        let suite = MlDsaSuite::MlDsa65;
        let keypair = generate_mldsa_keypair_from_fips_seed(suite, &[0x52; 32]).unwrap();
        let mut rng = deterministic_chacha20_rng(
            HedgedRngSeed::from_entropy([0x73; 32]),
            b"soranet-pq:typed-verifier",
        );
        let signed = sign_mldsa(suite, keypair.secret_key(), &[], b"", &mut rng).unwrap();
        assert!(verify_mldsa65_detached(signed.as_bytes(), b"", keypair.public_key()).is_ok());
        assert!(
            verify_mldsa65_detached(signed.as_bytes(), b"changed", keypair.public_key()).is_err()
        );
        assert!(verify_mldsa65_detached(&[], b"", keypair.public_key()).is_err());
    }
}
