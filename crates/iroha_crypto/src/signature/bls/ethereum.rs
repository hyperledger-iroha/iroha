//! Ethereum consensus BLS12-381 proof-of-possession verification.
//!
//! Ethereum uses the IETF BLS min-pk proof-of-possession ciphersuite directly. This is deliberately
//! separate from Iroha's contextual BLS signatures: the message is hashed to G2 with Ethereum's
//! standard ciphersuite DST and is not wrapped in an Iroha message context.
use super::pairing::StackPairing;
use crate::Error;
use blstrs::{G1Affine, G1Projective, G2Affine, G2Projective};
use group::{Curve as _, Group as _, prime::PrimeCurveAffine as _};
use parking_lot::{Mutex, RwLock};
/// IETF BLS min-pk proof-of-possession signature ciphersuite DST used by Ethereum consensus.
pub const ETHEREUM_BLS_POP_DST: &[u8] = b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_";
/// Positions of an Ethereum sync committee.
const COMMITTEE: usize = 512;
/// Keys that one thread parses before it takes more.
const KEYS_PER_JOB: usize = 16;
/// Compressed public key.
type Key = [u8; 48];
/// Uncompressed encoding of a valid public key, or [`INVALID`].
type Parsed = [u8; 96];
/// Stands for a key that is not valid. No point has this encoding.
const INVALID: Parsed = [0; 96];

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
        if let Some(index) = parse(keys).iter().position(|parsed| *parsed == INVALID)
            && index < keys.len()
        {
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
        aggregate += sum(&parse(keys)[..keys.len()])?;
    }
    verify_aggregate(&aggregate, message, signature)
}
/// Verify the fast aggregate signature of the sync-committee positions set in `participants`
/// (an SSZ `Bitvector[512]`, least-significant bit first).
///
/// The verdict is that of [`ethereum_bls_pop_fast_aggregate_verify`] over the keys of those
/// positions. A committee signs for 27 hours, so the parsed keys of the last few committees are
/// kept. Pass only a committee that is already trusted, so that a stranger's input cannot
/// displace one that is in use.
///
/// Repeated keys are intentionally retained: Ethereum sync committees are sampled with
/// replacement, so one validator can occupy multiple positions and contributes once per set
/// participation bit.
///
/// # Errors
///
/// As for [`ethereum_bls_pop_fast_aggregate_verify`]. An invalid key matters only at a
/// participating position.
pub fn ethereum_bls_pop_verify_committee(
    committee: &[Key; COMMITTEE],
    participants: &[u8; COMMITTEE / 8],
    message: &[u8],
    signature: &[u8; 96],
) -> Result<(), Error> {
    let aggregate = ParsedCommittees::sum(&COMMITTEES, committee, participants)?;
    verify_aggregate(&aggregate, message, signature)
}
/// Parse at most [`COMMITTEE`] keys, each into its uncompressed encoding or [`INVALID`].
#[expect(
    clippy::large_stack_arrays,
    reason = "The protocol fixes 512 keys; bounded stack scratch avoids unadmitted verifier allocations"
)]
fn parse(keys: &[Key]) -> [Parsed; COMMITTEE] {
    let mut parsed = [INVALID; COMMITTEE];
    let mut chunks = keys
        .chunks(KEYS_PER_JOB)
        .zip(parsed.chunks_mut(KEYS_PER_JOB))
        .map(Mutex::new);
    let jobs: [_; COMMITTEE / KEYS_PER_JOB] = std::array::from_fn(|_| chunks.next());
    crate::parallel::for_each(keys.len().div_ceil(KEYS_PER_JOB), |job| {
        if let Some(job) = &jobs[job] {
            let (keys, parsed) = &mut *job.lock();
            for (key, parsed) in keys.iter().zip(parsed.iter_mut()) {
                *parsed = parse_public_key(key).map_or(INVALID, |point| point.to_uncompressed());
            }
        }
    });
    parsed
}
/// Add up valid keys. The points were checked when they were parsed.
fn sum<'a>(parsed: impl IntoIterator<Item = &'a Parsed>) -> Result<G1Projective, Error> {
    parsed
        .into_iter()
        .try_fold(G1Projective::identity(), |aggregate, parsed| {
            if *parsed == INVALID {
                return Err(Error::BadSignature);
            }
            G1Affine::from_uncompressed_unchecked(parsed)
                .into_option()
                .map(|point| aggregate + point)
                .ok_or(Error::BadSignature)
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
/// The parsed keys of recently used sync committees, in fixed storage.
///
/// An entry maps the exact compressed bytes to the result of the complete parser, invalid keys
/// included, so a hit never changes a verdict. The initial entries map the all-zero committee,
/// which has no valid key.
struct ParsedCommittees {
    entries: [([Key; COMMITTEE], [Parsed; COMMITTEE]); ParsedCommittees::CAPACITY],
    /// The entry to replace next.
    next: usize,
}
/// Public keys only. A reader holds the lock while it adds up points, a writer while it copies one
/// entry, and neither calls out.
static COMMITTEES: RwLock<ParsedCommittees> = RwLock::new(ParsedCommittees::new());
impl ParsedCommittees {
    /// The committees before and after a period boundary, on two networks.
    const CAPACITY: usize = 4;

    const fn new() -> Self {
        Self {
            entries: [([[0; 48]; COMMITTEE], [INVALID; COMMITTEE]); Self::CAPACITY],
            next: 0,
        }
    }
    fn get(&self, committee: &[Key; COMMITTEE]) -> Option<&[Parsed; COMMITTEE]> {
        self.entries
            .iter()
            .find(|(keys, _)| keys == committee)
            .map(|(_, parsed)| parsed)
    }
    /// Add up the keys of `participants`, parsing `committee` first if it is not known.
    fn sum(
        known: &RwLock<Self>,
        committee: &[Key; COMMITTEE],
        participants: &[u8; COMMITTEE / 8],
    ) -> Result<G1Projective, Error> {
        let add = |parsed: &[Parsed; COMMITTEE]| {
            sum(parsed.iter().enumerate().filter_map(|(position, parsed)| {
                (participants[position / 8] & (1 << (position % 8)) != 0).then_some(parsed)
            }))
        };
        if let Some(parsed) = known.read().get(committee) {
            return add(parsed);
        }
        // Parse without the lock: other committees stay available, and two callers that miss
        // at once only do the work twice.
        let parsed = parse(committee);
        let mut known = known.write();
        if known.get(committee).is_none() {
            let next = known.next;
            known.entries[next].0 = *committee;
            known.entries[next].1 = parsed;
            known.next = (next + 1) % Self::CAPACITY;
        }
        drop(known);
        add(&parsed)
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
        let known = RwLock::new(ParsedCommittees::new());
        let sets = [
            everyone,
            bits(&|_| false),
            bits(&|position| position == 0),
            bits(&|position| position % 50 != 40),
            bits(&|position| position == 40),
            bits(&|position| position % 3 != 0),
        ];
        // The second round finds every committee known.
        let mut accepted = 0;
        for (committee, participants) in [&committee, &invalid, &committee, &invalid]
            .into_iter()
            .flat_map(|committee| sets.iter().map(move |set| (committee, set)))
        {
            let chosen = |position: usize| participants[position / 8] & (1 << (position % 8)) != 0;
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
                let committee_verdict = ParsedCommittees::sum(&known, committee, participants)
                    .and_then(|sum| verify_aggregate(&sum, message, &signature));
                assert_eq!(committee_verdict.is_ok(), expected);
                accepted += usize::from(expected);
            }
        }
        // Every set but the empty one signs for the valid committee. Only two sets avoid the
        // invalid keys of the other.
        assert_eq!(accepted, 2 * (5 + 2));
        assert_eq!(known.read().next, 2, "each committee was parsed once");
        ethereum_bls_pop_verify_committee(
            &committee,
            &everyone,
            message,
            &signatures
                .iter()
                .fold(G2Projective::identity(), |sum, signature| sum + signature)
                .to_affine()
                .to_compressed(),
        )
        .expect("the public entry point");
    }
    #[test]
    fn known_committees_are_matched_by_all_bytes_and_replaced_in_turn() {
        let known = RwLock::new(ParsedCommittees::new());
        let committee = |last: u64| {
            let mut committee = [key_and_signature(3, b"").0; COMMITTEE];
            committee[COMMITTEE - 1] = key_and_signature(last, b"").0;
            committee
        };
        let mut last_only = [0; COMMITTEE / 8];
        last_only[COMMITTEE / 8 - 1] = 0x80;
        for secret in 1..=6 {
            let sum = ParsedCommittees::sum(&known, &committee(secret), &last_only).unwrap();
            assert_eq!(sum, G1Projective::generator() * Scalar::from(secret));
        }
        let known = known.read();
        for secret in 1..=6 {
            assert_eq!(known.get(&committee(secret)).is_some(), secret > 2);
        }
        // The storage a new process starts with knows only the all-zero committee.
        let empty = RwLock::new(ParsedCommittees::new());
        assert!(ParsedCommittees::sum(&empty, &[[0; 48]; COMMITTEE], &last_only).is_err());
        assert_eq!(empty.read().next, 0);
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
