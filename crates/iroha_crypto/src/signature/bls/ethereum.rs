//! Ethereum consensus BLS12-381 proof-of-possession verification.
//!
//! Ethereum uses the IETF BLS min-pk proof-of-possession ciphersuite directly. This is deliberately
//! separate from Iroha's contextual BLS signatures: the message is hashed to G2 with Ethereum's
//! standard ciphersuite DST and is not wrapped in an Iroha message context.
use super::pairing::StackPairing;
use crate::Error;
use blstrs::{G1Affine, G1Projective, G2Affine, G2Projective};
use group::{Curve as _, Group as _, prime::PrimeCurveAffine as _};
/// IETF BLS min-pk proof-of-possession signature ciphersuite DST used by Ethereum consensus.
pub const ETHEREUM_BLS_POP_DST: &[u8] = b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_";
/// Validate one compressed Ethereum BLS min-pk public key.
///
/// Validation checks the canonical 48-byte encoding, curve membership,
/// subgroup membership, and rejects the identity point as required by
/// `KeyValidate` in the BLS proof-of-possession ciphersuite.
///
/// # Errors
///
/// Returns [`Error::BadSignature`] when the compressed key is non-canonical,
/// is not a valid subgroup point, or encodes the identity.
pub fn ethereum_bls_pop_validate_public_key(public_key: &[u8; 48]) -> Result<(), Error> {
    parse_public_key(public_key).map(|_| ())
}
/// Verify an Ethereum BLS fast aggregate signature over one message.
///
/// `public_keys` contains one entry for every participating sync-committee position. Repeated keys
/// are intentionally retained: Ethereum sync committees are sampled with replacement, so one
/// validator can occupy multiple positions and contributes once per set participation bit.
///
/// This function implements the standard min-pk proof-of-possession `FastAggregateVerify`
/// operation. It rejects an empty participant set, malformed/non-canonical points, subgroup-invalid
/// points, identity inputs, and public-key aggregates that cancel to the identity.
///
/// # Errors
///
/// Returns [`Error::BadSignature`] when there are no participants, any key or
/// the signature is invalid, the aggregate key is the identity, or the pairing
/// equation does not verify for `message`.
pub fn ethereum_bls_pop_fast_aggregate_verify(
    public_keys: &[[u8; 48]],
    message: &[u8],
    signature: &[u8; 96],
) -> Result<(), Error> {
    let keys = public_keys
        .iter()
        .map(|public_key| parse_public_key(public_key).ok());
    verify_aggregate(keys, message, signature)
}
/// Decoded public keys of one sync committee, in committee order.
///
/// Decoding a compressed key takes a square root and a subgroup check, which is nearly the whole
/// cost of a fast aggregate verification over hundreds of keys. The same committee signs for more
/// than a day, so its owner decodes it once. A key that fails `KeyValidate` stays in its position
/// and refuses exactly the verifications that select it, as decoding it there would.
pub struct EthereumBlsCommitteeKeys(Vec<Option<G1Affine>>);
impl EthereumBlsCommitteeKeys {
    /// Decode `public_keys`, or return `None` when their memory cannot be reserved.
    #[must_use]
    pub fn decode<'a>(public_keys: impl ExactSizeIterator<Item = &'a [u8; 48]>) -> Option<Self> {
        let mut keys = Vec::new();
        keys.try_reserve_exact(public_keys.len()).ok()?;
        keys.extend(public_keys.map(|public_key| parse_public_key(public_key).ok()));
        Some(Self(keys))
    }
    /// Return the first position whose key fails
    /// [`ethereum_bls_pop_validate_public_key`].
    #[must_use]
    pub fn first_invalid(&self) -> Option<usize> {
        self.0.iter().position(Option::is_none)
    }
    /// Verify one aggregate signature of the `positions` over `message`, exactly as
    /// [`ethereum_bls_pop_fast_aggregate_verify`] does for their compressed keys.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BadSignature`] where that function does, and for a position outside the
    /// committee.
    pub fn fast_aggregate_verify(
        &self,
        positions: impl Iterator<Item = usize>,
        message: &[u8],
        signature: &[u8; 96],
    ) -> Result<(), Error> {
        let keys = positions.map(|position| self.0.get(position).copied().flatten());
        verify_aggregate(keys, message, signature)
    }
}
/// Verify `signature` over `message` under the sum of `public_keys`; `None` is an invalid key.
fn verify_aggregate(
    public_keys: impl Iterator<Item = Option<G1Affine>>,
    message: &[u8],
    signature: &[u8; 96],
) -> Result<(), Error> {
    let mut aggregate_public_key = G1Projective::identity();
    for public_key in public_keys {
        aggregate_public_key += public_key.ok_or(Error::BadSignature)?;
    }
    // Also refuses an empty selection.
    if bool::from(aggregate_public_key.is_identity()) {
        return Err(Error::BadSignature);
    }
    let signature = parse_signature(signature)?;
    let message_point = G2Projective::hash_to_curve(message, ETHEREUM_BLS_POP_DST, &[]).to_affine();
    let aggregate_public_key = aggregate_public_key.to_affine();
    if StackPairing::verify_normal(
        ETHEREUM_BLS_POP_DST,
        &aggregate_public_key,
        &message_point,
        &signature,
    ) {
        Ok(())
    } else {
        Err(Error::BadSignature)
    }
}
fn parse_public_key(bytes: &[u8; 48]) -> Result<G1Affine, Error> {
    let Some(point) = G1Affine::from_compressed(bytes).into_option() else {
        return Err(Error::BadSignature);
    };
    if bool::from(point.is_identity()) || point.to_compressed() != *bytes {
        return Err(Error::BadSignature);
    }
    Ok(point)
}
fn parse_signature(bytes: &[u8; 96]) -> Result<G2Affine, Error> {
    let Some(point) = G2Affine::from_compressed(bytes).into_option() else {
        return Err(Error::BadSignature);
    };
    if bool::from(point.is_identity()) || point.to_compressed() != *bytes {
        return Err(Error::BadSignature);
    }
    Ok(point)
}
#[cfg(test)]
mod tests {
    use super::*;
    use blstrs::{G1Projective, G2Projective, Scalar};
    fn key_and_signature(secret: u64, message: &[u8]) -> ([u8; 48], G2Projective) {
        let scalar = Scalar::from(secret);
        let public_key = (G1Projective::generator() * scalar)
            .to_affine()
            .to_compressed();
        let signature = G2Projective::hash_to_curve(message, ETHEREUM_BLS_POP_DST, &[]) * scalar;
        (public_key, signature)
    }
    #[test]
    fn verifies_standard_pop_fast_aggregate() {
        let message = b"ethereum-consensus-signing-root";
        let (public_key_a, signature_a) = key_and_signature(7, message);
        let (public_key_b, signature_b) = key_and_signature(11, message);
        let signature = (signature_a + signature_b).to_affine().to_compressed();
        ethereum_bls_pop_fast_aggregate_verify(&[public_key_a, public_key_b], message, &signature)
            .expect("valid standard-DST aggregate");
    }
    #[test]
    fn repeated_committee_positions_are_not_deduplicated() {
        let message = b"duplicate sync committee position";
        let (public_key, signature) = key_and_signature(19, message);
        let repeated_signature = (signature + signature).to_affine().to_compressed();
        ethereum_bls_pop_fast_aggregate_verify(
            &[public_key, public_key],
            message,
            &repeated_signature,
        )
        .expect("the same validator may occupy two committee positions");
        assert!(
            ethereum_bls_pop_fast_aggregate_verify(&[public_key], message, &repeated_signature)
                .is_err()
        );
    }
    #[test]
    fn rejects_empty_malformed_identity_and_wrong_message_inputs() {
        let message = b"message";
        let (public_key, signature) = key_and_signature(23, message);
        let signature = signature.to_affine().to_compressed();
        assert!(ethereum_bls_pop_fast_aggregate_verify(&[], message, &signature).is_err());
        assert!(
            ethereum_bls_pop_fast_aggregate_verify(&[public_key], b"other", &signature).is_err()
        );
        let identity_public_key = G1Projective::identity().to_affine().to_compressed();
        assert!(ethereum_bls_pop_validate_public_key(&identity_public_key).is_err());
        assert!(
            ethereum_bls_pop_fast_aggregate_verify(&[identity_public_key], message, &signature)
                .is_err()
        );
        let identity_signature = G2Projective::identity().to_affine().to_compressed();
        assert!(
            ethereum_bls_pop_fast_aggregate_verify(&[public_key], message, &identity_signature)
                .is_err()
        );
        let malformed_public_key = [0xff; 48];
        let malformed_signature = [0xff; 96];
        assert!(ethereum_bls_pop_validate_public_key(&malformed_public_key).is_err());
        assert!(
            ethereum_bls_pop_fast_aggregate_verify(&[public_key], message, &malformed_signature)
                .is_err()
        );
    }
    #[test]
    fn decoded_committee_decides_like_the_compressed_keys() {
        let message = b"decoded committee";
        let signer = |secret| key_and_signature(secret, message);
        let ((a, sign_a), (b, sign_b)) = (signer(31), signer(37));
        let negated_a = (-(G1Projective::generator() * Scalar::from(31_u64)))
            .to_affine()
            .to_compressed();
        let committee = [a, b, a, [0xff; 48], negated_a];
        let keys = EthereumBlsCommitteeKeys::decode(committee.iter()).expect("decode");
        assert_eq!(keys.first_invalid(), Some(3));
        let valid = EthereumBlsCommitteeKeys::decode(committee[..3].iter()).expect("decode");
        assert_eq!(valid.first_invalid(), None);
        let compress = |signature: G2Projective| signature.to_affine().to_compressed();
        let mut accepted = 0;
        for signature in [
            compress(sign_a),
            compress(sign_a + sign_b),
            compress(sign_a + sign_b + sign_a),
            compress(G2Projective::identity()),
            [0xff; 96],
        ] {
            for selection in 0_u32..1 << committee.len() {
                let positions = (0..committee.len()).filter(|index| selection >> index & 1 == 1);
                let selected: Vec<_> = positions.clone().map(|index| committee[index]).collect();
                let decision = keys.fast_aggregate_verify(positions, message, &signature);
                assert_eq!(
                    decision.is_ok(),
                    ethereum_bls_pop_fast_aggregate_verify(&selected, message, &signature).is_ok(),
                    "selection {selection:05b}"
                );
                accepted += usize::from(decision.is_ok());
            }
        }
        assert!(accepted >= 4, "honest selections verify: {accepted}");
        assert!(
            keys.fast_aggregate_verify([5].into_iter(), message, &compress(sign_a))
                .is_err()
        );
    }
    #[test]
    fn rejects_cancelling_keys_and_non_standard_dst() {
        let message = b"domain separation is consensus critical";
        let scalar = Scalar::from(29_u64);
        let public_key = G1Projective::generator() * scalar;
        let public_key_bytes = public_key.to_affine().to_compressed();
        let negated_public_key_bytes = (-public_key).to_affine().to_compressed();
        let valid_signature = (G2Projective::hash_to_curve(message, ETHEREUM_BLS_POP_DST, &[])
            * scalar)
            .to_affine()
            .to_compressed();
        assert!(
            ethereum_bls_pop_fast_aggregate_verify(
                &[public_key_bytes, negated_public_key_bytes],
                message,
                &valid_signature,
            )
            .is_err()
        );
        let wrong_dst_signature = (G2Projective::hash_to_curve(
            message,
            b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_NUL_",
            &[],
        ) * scalar)
            .to_affine()
            .to_compressed();
        assert!(
            ethereum_bls_pop_fast_aggregate_verify(
                &[public_key_bytes],
                message,
                &wrong_dst_signature,
            )
            .is_err()
        );
    }
}
