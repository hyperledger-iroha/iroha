//! ML-DSA-65 detached signatures in canonical committee order.
//!
//! There is no algebraic aggregation. Every named member must authenticate the
//! correct message. The enclosing verifier checks the exact quorum, instance,
//! epoch, bitmap and timeout shape before calling these relations.

use super::AggregationError;
use crate::types::{
    AggregateSignature, MAX_ML_DSA_SIGNATURES, ML_DSA_SIGNATURE_LEN, PublicKey, Signature,
};

/// Verify a single ML-DSA-65 consensus statement.
pub fn verify(key: &PublicKey, preimage: &[u8], signature: &Signature) -> bool {
    key.is_mldsa()
        && signature.bls().is_none()
        && iroha_crypto::consensus_verify_mldsa(key.as_bytes(), preimage, signature.as_bytes())
}

/// Assemble already verified detached votes, in the signers' canonical order.
///
/// # Errors
/// An empty, oversized, mixed-suite or unallocatable bundle.
pub fn aggregate(signatures: &[Signature]) -> Result<AggregateSignature, AggregationError> {
    if !(1..=MAX_ML_DSA_SIGNATURES).contains(&signatures.len())
        || signatures.iter().any(|s| s.bls().is_some())
    {
        return Err(AggregationError::InvalidInput);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(signatures.len() * ML_DSA_SIGNATURE_LEN)
        .map_err(|_| AggregationError::Refused)?;
    for signature in signatures {
        bytes.extend_from_slice(signature.as_bytes());
    }
    Ok(AggregateSignature::bundle(bytes))
}

/// Check every detached signature under the exact ordered QC signers.
pub fn verify_aggregate(keys: &[&PublicKey], preimage: &[u8], bundle: &AggregateSignature) -> bool {
    (1..=MAX_ML_DSA_SIGNATURES).contains(&keys.len())
        && bundle.as_bytes().len() == keys.len() * ML_DSA_SIGNATURE_LEN
        && keys.windows(2).all(|p| p[0] < p[1])
        && keys
            .iter()
            .zip(bundle.as_bytes().chunks_exact(ML_DSA_SIGNATURE_LEN))
            .all(|(key, signature)| {
                key.is_mldsa()
                    && iroha_crypto::consensus_verify_mldsa(key.as_bytes(), preimage, signature)
            })
}

/// Check a timeout certificate. The common verifier groups keys by signed high
/// PrepareQC view. Restore committee order without losing the per-key message.
pub fn verify_aggregate_multi(
    groups: &[(Vec<&PublicKey>, Vec<u8>)],
    bundle: &AggregateSignature,
) -> bool {
    if groups.is_empty() || groups.len() > MAX_ML_DSA_SIGNATURES {
        return false;
    }
    let mut slots = [None; MAX_ML_DSA_SIGNATURES];
    let mut count = 0;
    for (keys, message) in groups {
        if keys.is_empty() || keys.len() > MAX_ML_DSA_SIGNATURES - count {
            return false;
        }
        for &key in keys {
            if !key.is_mldsa() {
                return false;
            }
            slots[count] = Some((key, message.as_slice()));
            count += 1;
        }
    }
    if bundle.as_bytes().len() != count * ML_DSA_SIGNATURE_LEN {
        return false;
    }
    let occupied = &mut slots[..count];
    occupied.sort_unstable_by_key(|slot| slot.expect("filled slot").0);
    if occupied
        .windows(2)
        .any(|p| p[0].unwrap().0 == p[1].unwrap().0)
    {
        return false;
    }
    occupied
        .iter()
        .flatten()
        .zip(bundle.as_bytes().chunks_exact(ML_DSA_SIGNATURE_LEN))
        .all(|((key, message), signature)| {
            iroha_crypto::consensus_verify_mldsa(key.as_bytes(), message, signature)
        })
}

#[cfg(test)]
#[path = "mldsa_tests.rs"]
pub(crate) mod tests;
