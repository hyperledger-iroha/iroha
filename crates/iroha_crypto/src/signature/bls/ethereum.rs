//! Ethereum consensus BLS12-381 proof-of-possession verification.
//!
//! Ethereum uses the IETF BLS min-pk proof-of-possession ciphersuite directly. This is deliberately
//! separate from Iroha's contextual BLS signatures: the message is hashed to G2 with Ethereum's
//! standard ciphersuite DST and is not wrapped in an Iroha message context.
use super::pairing::StackPairing;
use crate::Error;
use blstrs::{G1Affine, G1Projective, G2Affine, G2Projective};
use group::{Curve as _, Group as _, prime::PrimeCurveAffine as _};
use parking_lot::Mutex;
/// IETF BLS min-pk proof-of-possession signature ciphersuite DST used by Ethereum consensus.
pub const ETHEREUM_BLS_POP_DST: &[u8] = b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_";
/// Positions of an Ethereum sync committee.
const COMMITTEE: usize = 512;
/// Keys that one thread parses before it takes more.
const KEYS_PER_JOB: usize = 16;
/// Compressed public key.
type Key = [u8; 48];
/// IETF BLS min-pk ciphersuite DST under which a key signs its own proof of possession.
const BLS_POP_PROOF_DST: &[u8] = b"BLS_POP_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_";

/// Validate one compressed Ethereum BLS min-pk public key.
///
/// The rules are those of [`ethereum_bls_pop_validate_public_keys`].
///
/// # Errors
///
/// Returns an error when the key is non-canonical, is not a valid subgroup point, or encodes the
/// identity.
pub fn ethereum_bls_pop_validate_public_key(public_key: &Key) -> Result<(), Error> {
    parse_public_key(public_key).map(|_| ())
}
/// Validate compressed Ethereum BLS min-pk public keys.
///
/// Validation checks the canonical 48-byte encoding, curve membership,
/// subgroup membership, and rejects the identity point as required by
/// `KeyValidate` in the BLS proof-of-possession ciphersuite. Several threads
/// share the keys; the result does not depend on them.
///
/// # Errors
///
/// Returns the index of the first key that is non-canonical, is not a valid
/// subgroup point, or encodes the identity.
pub fn ethereum_bls_pop_validate_public_keys(public_keys: &[Key]) -> Result<(), usize> {
    let mut valid = 0;
    for keys in public_keys.chunks(COMMITTEE) {
        if let Some(index) = parse(keys)[..keys.len()].iter().position(Option::is_none) {
            return Err(valid + index);
        }
        valid += keys.len();
    }
    Ok(())
}
/// Verify an Ethereum BLS fast aggregate signature over one message.
///
/// Every entry of `public_keys` contributes, repeated keys included.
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
    public_keys: &[Key],
    message: &[u8],
    signature: &[u8; 96],
) -> Result<(), Error> {
    let mut aggregate = G1Projective::identity();
    for keys in public_keys.chunks(COMMITTEE) {
        aggregate += sum(parse(keys)[..keys.len()].iter().copied())?;
    }
    verify_aggregate(&aggregate, message, signature)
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
    pub fn decode(public_keys: &[Key]) -> Option<Self> {
        let mut keys = Vec::new();
        keys.try_reserve_exact(public_keys.len()).ok()?;
        for chunk in public_keys.chunks(COMMITTEE) {
            keys.extend_from_slice(&parse(chunk)[..chunk.len()]);
        }
        Some(Self(keys))
    }
    /// Return the first position whose key fails
    /// [`ethereum_bls_pop_validate_public_keys`].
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
        verify_aggregate(&sum(keys)?, message, signature)
    }
}
/// Parse at most [`COMMITTEE`] keys, retaining invalid positions as `None`.
#[expect(
    clippy::large_stack_arrays,
    reason = "The protocol fixes 512 keys; bounded stack scratch avoids unadmitted verifier allocations"
)]
fn parse(keys: &[Key]) -> [Option<G1Affine>; COMMITTEE] {
    let mut parsed = [None; COMMITTEE];
    let mut chunks = keys
        .chunks(KEYS_PER_JOB)
        .zip(parsed.chunks_mut(KEYS_PER_JOB))
        .map(Mutex::new);
    let jobs: [_; COMMITTEE / KEYS_PER_JOB] = std::array::from_fn(|_| chunks.next());
    crate::parallel::for_each(keys.len().div_ceil(KEYS_PER_JOB), |job| {
        if let Some(job) = &jobs[job] {
            let (keys, parsed) = &mut *job.lock();
            for (key, parsed) in keys.iter().zip(parsed.iter_mut()) {
                *parsed = parse_public_key(key).ok();
            }
        }
    });
    parsed
}
/// Add up valid keys. The points were checked when they were parsed.
fn sum(mut parsed: impl Iterator<Item = Option<G1Affine>>) -> Result<G1Projective, Error> {
    parsed.try_fold(G1Projective::identity(), |aggregate, point| {
        Ok(aggregate + point.ok_or(Error::BadSignature)?)
    })
}
fn verify_aggregate(
    aggregate: &G1Projective,
    message: &[u8],
    signature: &[u8; 96],
) -> Result<(), Error> {
    // No participants add up to the identity as well.
    if bool::from(aggregate.is_identity()) {
        return Err(Error::BadSignature);
    }
    let signature = parse_signature(signature)?;
    let message_point = G2Projective::hash_to_curve(message, ETHEREUM_BLS_POP_DST, &[]).to_affine();
    if StackPairing::verify_normal(
        ETHEREUM_BLS_POP_DST,
        &aggregate.to_affine(),
        &message_point,
        &signature,
    ) {
        Ok(())
    } else {
        Err(Error::BadSignature)
    }
}
/// Verify that the holder of a BLS min-pk `public_key` signed `message` as its proof of possession.
///
/// A key must pass this check before [`ethereum_bls_pop_fast_aggregate_verify`] may use it: without
/// it, a key chosen from other signers' keys could forge their part of an aggregate. The IETF
/// scheme signs the key itself; protocols such as Solana's sign a message that also names the
/// key's account, so the caller builds the message.
///
/// # Errors
///
/// Returns [`Error::BadSignature`] when the key or the proof is malformed, outside its subgroup or
/// the identity, or the proof does not verify for `message`.
pub fn bls_pop_verify_possession(
    public_key: &[u8; 48],
    message: &[u8],
    proof: &[u8; 96],
) -> Result<(), Error> {
    let public_key = parse_public_key(public_key)?;
    let proof = parse_signature(proof)?;
    let message_point = G2Projective::hash_to_curve(message, BLS_POP_PROOF_DST, &[]).to_affine();
    if StackPairing::verify_normal(BLS_POP_PROOF_DST, &public_key, &message_point, &proof) {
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
    fn possession_is_bound_to_the_key_the_message_and_its_own_ciphersuite() {
        let message = b"ALPENGLOW vote account and key";
        let prove = |secret: u64, dst: &[u8]| {
            (G2Projective::hash_to_curve(message, dst, &[]) * Scalar::from(secret))
                .to_affine()
                .to_compressed()
        };
        let (public_key, _) = key_and_signature(7, message);
        let (other_key, _) = key_and_signature(11, message);
        let proof = prove(7, BLS_POP_PROOF_DST);
        bls_pop_verify_possession(&public_key, message, &proof).expect("proof of possession");
        assert!(bls_pop_verify_possession(&other_key, message, &proof).is_err());
        assert!(bls_pop_verify_possession(&public_key, b"other", &proof).is_err());
        assert!(
            bls_pop_verify_possession(&public_key, message, &prove(7, ETHEREUM_BLS_POP_DST))
                .is_err(),
            "a vote is not a proof of possession"
        );
        assert!(bls_pop_verify_possession(&[0xff; 48], message, &proof).is_err());
        assert!(bls_pop_verify_possession(&public_key, message, &[0xff; 96]).is_err());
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
        assert_eq!(
            ethereum_bls_pop_validate_public_keys(&[public_key, identity_public_key]),
            Err(1)
        );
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
        assert_eq!(
            ethereum_bls_pop_validate_public_keys(&[malformed_public_key, public_key]),
            Err(0)
        );
        assert!(
            ethereum_bls_pop_fast_aggregate_verify(&[public_key], message, &malformed_signature)
                .is_err()
        );
    }
    /// `FastAggregateVerify` one key after the other, as the ciphersuite states it.
    fn one_by_one(
        keys: impl Iterator<Item = [u8; 48]>,
        message: &[u8],
        signature: &[u8; 96],
    ) -> Result<(), Error> {
        let mut aggregate = G1Projective::identity();
        for key in keys {
            aggregate += parse_public_key(&key)?;
        }
        verify_aggregate(&aggregate, message, signature)
    }
    /// One encoding of every way a key can be invalid.
    fn invalid_keys() -> Vec<[u8; 48]> {
        let (valid, _) = key_and_signature(5, b"");
        let flagged = |mask: u8| {
            let mut key = valid;
            key[0] ^= mask;
            key
        };
        let small = |x: u8| {
            let mut key = [0; 48];
            (key[0], key[47]) = (0x80, x);
            key
        };
        let on_curve =
            |x: &u8| bool::from(G1Affine::from_compressed_unchecked(&small(*x)).is_some());
        let outside_subgroup = small((1..=u8::MAX).find(on_curve).unwrap());
        let outside_curve = small((1..=u8::MAX).find(|x| !on_curve(x)).unwrap());
        // The field modulus itself: x = 0 written a second way.
        let mut unreduced = [0; 48];
        hex::decode_to_slice(
            "9a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f624\
             1eabfffeb153ffffb9feffffffffaaab",
            &mut unreduced,
        )
        .unwrap();
        let mut identity_with_data = [0; 48];
        (identity_with_data[0], identity_with_data[47]) = (0xc0, 1);
        vec![
            outside_subgroup,
            outside_curve,
            unreduced,
            G1Projective::identity().to_affine().to_compressed(),
            identity_with_data,
            flagged(0x80), // not marked as compressed
            flagged(0x40), // marked as the identity
            [0; 48],
            [0xff; 48],
        ]
    }
    #[test]
    fn invalid_keys_are_refused_at_every_position() {
        let (valid, _) = key_and_signature(5, b"");
        assert_eq!(ethereum_bls_pop_validate_public_keys(&[]), Ok(()));
        for invalid in invalid_keys() {
            assert!(parse_public_key(&invalid).is_err(), "{invalid:02x?}");
            for (count, index) in [(1, 0), (17, 16), (512, 0), (512, 511), (600, 555)] {
                let mut keys = vec![valid; count];
                assert_eq!(ethereum_bls_pop_validate_public_keys(&keys), Ok(()));
                keys[index] = invalid;
                *keys.last_mut().unwrap() = invalid;
                assert_eq!(ethereum_bls_pop_validate_public_keys(&keys), Err(index));
            }
        }
        // The other sign of y is another valid key.
        let mut negated = valid;
        negated[0] ^= 0x20;
        assert_eq!(ethereum_bls_pop_validate_public_keys(&[negated]), Ok(()));
    }
    #[test]
    fn committees_verify_as_their_participants_one_by_one() {
        let message = b"sync committee signing root";
        let (keys, signatures): (Vec<_>, Vec<_>) = (0..COMMITTEE as u64)
            .map(|index| key_and_signature(1 + index % 400, message))
            .unzip();
        let committee: [[u8; 48]; COMMITTEE] = keys.try_into().unwrap();
        let mut invalid = committee;
        for (index, key) in invalid_keys().into_iter().enumerate() {
            invalid[40 + 50 * index] = key;
        }
        let bits = |chosen: &dyn Fn(usize) -> bool| {
            let mut bits = [0; COMMITTEE / 8];
            for position in (0..COMMITTEE).filter(|position| chosen(*position)) {
                bits[position / 8] |= 1 << (position % 8);
            }
            bits
        };
        let everyone = bits(&|_| true);
        let sets = [
            everyone,
            bits(&|_| false),
            bits(&|position| position == 0),
            bits(&|position| position % 50 != 40),
            bits(&|position| position == 40),
            bits(&|position| position % 3 != 0),
        ];
        let mut accepted = 0;
        for committee in [&committee, &invalid] {
            let decoded = EthereumBlsCommitteeKeys::decode(committee).unwrap();
            for participants in &sets {
                let chosen =
                    |position: usize| participants[position / 8] & (1 << (position % 8)) != 0;
                let signature = (0..COMMITTEE)
                    .filter(|position| chosen(*position))
                    .fold(G2Projective::identity(), |sum, position| {
                        sum + signatures[position]
                    })
                    .to_affine()
                    .to_compressed();
                for message in [&message[..], b"another message"] {
                    let keys = (0..COMMITTEE)
                        .filter(|position| chosen(*position))
                        .map(|position| committee[position]);
                    let expected = one_by_one(keys.clone(), message, &signature).is_ok();
                    let keys: Vec<_> = keys.collect();
                    let listed = ethereum_bls_pop_fast_aggregate_verify(&keys, message, &signature);
                    assert_eq!(listed.is_ok(), expected);
                    let committee_verdict = decoded.fast_aggregate_verify(
                        (0..COMMITTEE).filter(|position| chosen(*position)),
                        message,
                        &signature,
                    );
                    assert_eq!(committee_verdict.is_ok(), expected);
                    accepted += usize::from(expected);
                }
            }
        }
        // Every set but the empty one signs for the valid committee. Only two sets avoid the
        // invalid keys of the other.
        assert_eq!(accepted, 5 + 2);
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
        let keys = EthereumBlsCommitteeKeys::decode(&committee).expect("decode");
        assert_eq!(keys.first_invalid(), Some(3));
        let valid = EthereumBlsCommitteeKeys::decode(&committee[..3]).expect("decode");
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
