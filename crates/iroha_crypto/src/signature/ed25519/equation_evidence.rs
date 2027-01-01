//! Individual strict Ed25519 equations for local reuse across deterministic batches.

use super::{Ed25519ParsedPublicKey, Signature};

/// An individually verified, strict, unweighted Ed25519 equation for a 32-byte message.
/// Its private fields bind the original key, message and signature without a cache lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ed25519EquationEvidence {
    key: [u8; 32],
    message: [u8; 32],
    signature: [u8; 64],
}

impl Ed25519ParsedPublicKey {
    /// Check the original individual equation without reading or writing the signature success
    /// cache. A weighted batch success alone cannot create this evidence.
    #[must_use]
    pub fn verify_equation_for_evidence(
        &self,
        message: &[u8; 32],
        signature: &[u8],
    ) -> Option<Ed25519EquationEvidence> {
        let signature: &[u8; 64] = signature.try_into().ok()?;
        self.verification_point()
            .verify_equation::<false, true>(message, &Signature::from_bytes(signature))
            .ok()?;
        Some(Ed25519EquationEvidence {
            key: *self.as_bytes(),
            message: *message,
            signature: *signature,
        })
    }

    /// Check independent strict equations for one admitted key, replacing
    /// each destination with its own evidence or `None`. Only the table and
    /// conversion to affine coordinates are shared. No weighted equation or
    /// signature success cache participates.
    pub fn verify_equations_for_evidence<'a>(
        &self,
        inputs: impl ExactSizeIterator<
            Item = (&'a [u8], &'a [u8], &'a mut Option<Ed25519EquationEvidence>),
        >,
    ) {
        use curve25519_dalek::{edwards::EdwardsPoint, traits::Identity};

        // A short run cannot reliably amortize a new table. It can still
        // benefit from a warm key in the ordinary individual verifier.
        let count = inputs.len();
        if count < 8 {
            for (message, signature, slot) in inputs {
                *slot = message
                    .try_into()
                    .ok()
                    .and_then(|message| self.verify_equation_for_evidence(message, signature));
            }
            return;
        }

        // Keep this run's table local. A repeated public key is enough to
        // amortize it, but a speculative job must not populate retained
        // tables with unverified keys.
        let key = self.verification_point();
        let table = std::cell::OnceCell::new();
        let mut pending = inputs.fuse().peekable();
        while pending.peek().is_some() {
            // Dalek uses a single field inversion for all sixteen nonzero
            // projective Z coordinates. Padding uses the identity (Z=1),
            // which has no associated output and cannot grant evidence.
            let mut points = [EdwardsPoint::identity(); 16];
            let rows: [Option<_>; 16] = std::array::from_fn(|i| {
                let (message, bytes, slot) = pending.next()?;
                *slot = None;
                let message: &[u8; 32] = message.try_into().ok()?;
                let bytes: &[u8; 64] = bytes.try_into().ok()?;
                let signature = Signature::from_bytes(bytes);
                let terms = key.equation_terms(message, &signature).ok()?;
                // Try at most one reservation per run. Denied scratch can
                // change the multiplication algorithm, never the evidence.
                let comb = table.get_or_init(|| super::comb::RunComb::try_new(-key.point, count));
                points[i] = if let Some(comb) = comb {
                    comb.double_scalar(&terms.challenge, &terms.scalar)
                } else {
                    EdwardsPoint::vartime_double_scalar_mul_basepoint(
                        &terms.challenge,
                        &-key.point,
                        &terms.scalar,
                    )
                };
                Some((message, bytes, slot))
            });
            for (row, encoded) in rows.into_iter().zip(EdwardsPoint::compress_batch(&points)) {
                if let Some((message, signature, slot)) = row
                    && encoded.as_bytes() == &signature[..32]
                {
                    *slot = Some(Ed25519EquationEvidence {
                        key: *self.as_bytes(),
                        message: *message,
                        signature: *signature,
                    });
                }
            }
        }
    }
}

impl Ed25519EquationEvidence {
    pub(crate) fn matches(
        &self,
        message: &[u8],
        signature: &[u8],
        key: &Ed25519ParsedPublicKey,
    ) -> bool {
        self.key == *key.as_bytes() && self.message == message && self.signature == signature
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ed25519Sha512, is_verify_ok_cached, reset_verify_ok_cache_for_tests};
    use super::*;
    use crate::{
        Ed25519BatchScratch, ed25519_first_bad_preparsed_deterministic_with_scratch,
        ed25519_verify_batch_preparsed_deterministic_with_scratch,
        ed25519_verify_batch_with_equation_evidence,
    };

    #[test]
    fn exact_equations_preserve_full_mixed_and_duplicate_batch_verdicts_and_tls() {
        let (pk, sk) = Ed25519Sha512::keypair_from_seed(vec![0x72; 32]).unwrap();
        let key = Ed25519ParsedPublicKey::parse_cached(pk.as_bytes()).unwrap();
        let messages = [[1u8; 32], [2; 32], [3; 32], [1; 32], [4; 32]];
        let signatures = messages.map(|message| Ed25519Sha512::sign(&message, &sk));
        reset_verify_ok_cache_for_tests();
        let proofs = std::array::from_fn::<_, 5, _>(|i| {
            key.verify_equation_for_evidence(&messages[i], &signatures[i])
        });
        assert!(proofs.iter().all(Option::is_some));
        assert!(!is_verify_ok_cached(&pk, &messages[0], &signatures[0]));
        let other_sig = Ed25519Sha512::sign(&[0x88; 32], &sk);
        assert!(
            key.verify_equation_for_evidence(&messages[0], &other_sig)
                .is_none()
        );
        assert!(
            key.verify_equation_for_evidence(&messages[0], &[0; 7])
                .is_none()
        );
        for invalid in 0..=messages.len() {
            let signatures: [&[u8]; 5] = std::array::from_fn(|i| {
                if i == invalid {
                    other_sig.as_slice()
                } else {
                    signatures[i].as_slice()
                }
            });
            let messages = messages.each_ref().map(<[u8; 32]>::as_slice);
            for mask in 0u8..32 {
                let selected =
                    std::array::from_fn::<_, 5, _>(|i| proofs[i].filter(|_| mask & (1 << i) != 0));
                let run = |reuse| {
                    reset_verify_ok_cache_for_tests();
                    let mut scratch = Ed25519BatchScratch::default();
                    let keys = [key; 5];
                    let result = if reuse {
                        ed25519_verify_batch_with_equation_evidence(
                            &messages,
                            &signatures,
                            &keys,
                            &selected,
                            &mut scratch,
                        )
                    } else {
                        ed25519_verify_batch_preparsed_deterministic_with_scratch(
                            &messages,
                            &signatures,
                            &keys,
                            &mut scratch,
                        )
                    };
                    let cached = std::array::from_fn::<_, 5, _>(|i| {
                        is_verify_ok_cached(&pk, messages[i], signatures[i])
                    });
                    let first = result.err().map(|err| {
                        (
                            err.to_string(),
                            ed25519_first_bad_preparsed_deterministic_with_scratch(
                                &messages,
                                &signatures,
                                &keys,
                                &mut scratch,
                            ),
                        )
                    });
                    (cached, first)
                };
                assert_eq!(run(false), run(true), "invalid={invalid}, mask={mask}");
            }
        }
    }

    /// The larger scratch request is optional, including for invalid inputs.
    #[test]
    fn simultaneous_inversions_preserve_individual_proofs_and_clear_bad_slots() {
        let (pk, sk) = Ed25519Sha512::keypair_from_seed(vec![0x41; 32]).unwrap();
        let key = Ed25519ParsedPublicKey::parse_cached(pk.as_bytes()).unwrap();
        let (_, other_sk) = Ed25519Sha512::keypair_from_seed(vec![0x42; 32]).unwrap();
        let messages: Vec<_> = (0..65u8).map(|i| vec![i; 32]).collect();
        let signatures: Vec<_> = messages
            .iter()
            .map(|m| Ed25519Sha512::sign(m, &sk).to_vec())
            .collect();
        let seed = key
            .verify_equation_for_evidence(&[0; 32], &signatures[0])
            .unwrap();
        for malformed in [false, true] {
            let mut messages = messages.clone();
            let mut signatures = signatures.clone();
            if malformed {
                signatures[0].truncate(63);
                messages[6].push(1);
                signatures[7][32..].fill(255);
                signatures[9][..32].fill(0);
                signatures[9][0] = 1;
                signatures[15] = Ed25519Sha512::sign(&messages[15], &other_sk).to_vec();
                signatures.swap(16, 17);
                signatures[31][0] ^= 1;
                signatures[32].push(0);
                signatures[48..64].iter_mut().for_each(Vec::clear);
                messages[64].clear();
            }
            let expected: Vec<_> = messages
                .iter()
                .zip(&signatures)
                .map(|(m, s)| key.verify_equation_for_evidence(m.as_slice().try_into().ok()?, s))
                .collect();
            if !malformed {
                assert!(expected.iter().all(Option::is_some));
            }
            for n in [0, 1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 64, 65] {
                reset_verify_ok_cache_for_tests();
                let mut got = vec![Some(seed); n];
                key.verify_equations_for_evidence(
                    got.iter_mut()
                        .enumerate()
                        .map(|(i, out)| (messages[i].as_slice(), signatures[i].as_slice(), out)),
                );
                assert_eq!(got, expected[..n], "malformed={malformed}, n={n}");
                if n == 65 {
                    got.fill(Some(seed));
                    crate::test_allocations::with_allocation_failure(
                        std::mem::size_of::<[curve25519_dalek::edwards::EdwardsPoint; 513]>(),
                        || {
                            key.verify_equations_for_evidence(got.iter_mut().enumerate().map(
                                |(i, out)| (messages[i].as_slice(), signatures[i].as_slice(), out),
                            ));
                        },
                    );
                    assert_eq!(got, expected, "denied scratch, malformed={malformed}");
                }
                assert!(!is_verify_ok_cached(&pk, &messages[1], &signatures[1]));
            }
        }
    }
}
