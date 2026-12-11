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
}
