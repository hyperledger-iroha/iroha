//! Ed25519 signing, strict verification, and bounded ordinary caches.
//!
//! Single verification uses the uncofactored equation in [RFC 8032 §5.1.7].
//! The distinction between this equation and comparison modulo the cofactor
//! matters for consensus. See [Cinal and Sobolewski (2025)].
//!
//! Ordinary single verifications, single evidence calls and batch
//! singletons reuse signed comb tables after eight successful equations per
//! key. Each thread tracks up to 64 keys. Borrowed admission and strict point
//! validation use no retained tables. Multi-signature batches keep the original
//! deterministic transcript and check subgroup membership for every commitment.
//!
//! Grouped evidence may build a temporary key table immediately for
//! eight or more inputs. Runs of at least 64 use wider groups and fold
//! pairs of rows together. The key table expires at the end of the run.
//! When a table cannot be reserved, direct arithmetic checks each equation.
//!
//! [RFC 8032 §5.1.7]: https://www.rfc-editor.org/rfc/rfc8032#section-5.1.7
//! [Cinal and Sobolewski (2025)]: https://doi.org/10.24425/ijet.2025.153592

#[cfg(test)]
use crate::KeyGenOption;
use crate::{Error, ParseError};
use blake2::{Blake2b, digest::consts::U32};
use core::convert::TryFrom;
use curve25519_dalek::edwards::{CompressedEdwardsY, EdwardsPoint};
use ed25519_dalek::Signature;
#[cfg(feature = "rand")]
use rand::rngs::SysRng;
#[cfg(feature = "rand")]
use rand_core::TryCryptoRng;
use sha2::{Digest, Sha256};
#[cfg(not(all(
    feature = "ed25519-native",
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
use signature::Signer as _;
use zeroize::{Zeroize, Zeroizing};
pub type PublicKey = ed25519_dalek::VerifyingKey;
#[cfg(all(
    feature = "ed25519-native",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
mod native;
#[cfg(all(
    feature = "ed25519-native",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
pub(crate) use native::PrivateKey;
#[cfg(not(all(
    feature = "ed25519-native",
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
pub type PrivateKey = ed25519_dalek::SigningKey;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    format,
    string::ToString as _,
    vec::Vec,
};
mod comb;
mod equation_evidence;
pub use equation_evidence::Ed25519EquationEvidence;
mod public_key;
mod strict_point;
pub(crate) use public_key::KeyRejection;
pub(crate) use strict_point::is_strict_encoding;
/// Rejection from [`Ed25519Sha512::verify_uncached_with_strict_key`], in check order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UncachedRejection {
    /// The key failed the strict key relation.
    Key(KeyRejection),
    /// The signature failed the strict signature relation.
    Signature,
}
#[cfg(test)]
#[path = "ed25519/candidate_tests.rs"]
mod candidate_tests;

const VERIFY_OK_CACHE_LIMIT: usize = 8192;
// Two exact entries fit in each bucket, so this admits the same bounded
// working set as the generic cache without an unbounded per-thread footprint.
const VERIFY_OK_EXACT_CACHE_SIZE: usize = VERIFY_OK_CACHE_LIMIT / 2;
const VERIFY_OK_MAP_INITIAL_CAPACITY: usize = VERIFY_OK_CACHE_LIMIT;
const PUBLIC_KEY_PARSE_CACHE_LIMIT: usize = 32768;
const PUBLIC_KEY_PARSE_FAST_CACHE_SIZE: usize = 16384;
const EMPTY_PARSE_SLOT: u16 = u16::MAX;
const _: () = assert!(PUBLIC_KEY_PARSE_CACHE_LIMIT <= EMPTY_PARSE_SLOT as usize);
#[inline]
fn masked_cache_index(mixed: u64, cache_size: usize) -> usize {
    let Some(mask) = cache_size.checked_sub(1) else {
        return 0;
    };
    if !cache_size.is_power_of_two() {
        return 0;
    }
    let Ok(mask) = u64::try_from(mask) else {
        return 0;
    };
    usize::try_from(mixed & mask).unwrap_or_default()
}
#[inline]
fn u64_from_le_chunk(bytes: &[u8], offset: usize) -> u64 {
    let Some(end) = offset.checked_add(8) else {
        return 0;
    };
    let Some(chunk) = bytes.get(offset..end) else {
        return 0;
    };
    let Ok(chunk) = <[u8; 8]>::try_from(chunk) else {
        return 0;
    };
    u64::from_le_bytes(chunk)
}
enum PublicKeyParseOutcome {
    Valid(Box<PublicKey>),
    Invalid(KeyRejection),
}
impl PublicKeyParseOutcome {
    fn valid(key: PublicKey) -> Self {
        Self::Valid(Box::new(key))
    }
    fn invalid(error: KeyRejection) -> Self {
        Self::Invalid(error)
    }
    fn as_result(&self) -> Result<PublicKey, KeyRejection> {
        match self {
            Self::Valid(key) => Ok(**key),
            Self::Invalid(error) => Err(*error),
        }
    }
}
struct PublicKeyParseEntry {
    bytes: [u8; 32],
    outcome: PublicKeyParseOutcome,
}
struct PublicKeyParseCache {
    // Both lookup tables refer to the same outcome. Entries never move to a
    // different index until a reset clears both tables.
    fast: Box<[u16]>,
    map: HashMap<[u8; 32], u16>,
    entries: Vec<PublicKeyParseEntry>,
    #[cfg(test)]
    hits: usize,
    #[cfg(test)]
    misses: usize,
    #[cfg(test)]
    inserts: usize,
}
impl PublicKeyParseCache {
    fn new() -> Self {
        Self {
            fast: vec![EMPTY_PARSE_SLOT; PUBLIC_KEY_PARSE_FAST_CACHE_SIZE].into_boxed_slice(),
            map: HashMap::new(),
            entries: Vec::new(),
            #[cfg(test)]
            hits: 0,
            #[cfg(test)]
            misses: 0,
            #[cfg(test)]
            inserts: 0,
        }
    }
    fn get(&mut self, bytes: &[u8; 32]) -> Option<Result<PublicKey, KeyRejection>> {
        let slot = public_key_parse_fast_index(bytes);
        if let Some(entry) = self.entries.get(usize::from(self.fast[slot]))
            && entry.bytes == *bytes
        {
            #[cfg(test)]
            {
                self.hits = self.hits.saturating_add(1);
            }
            return Some(entry.outcome.as_result());
        }
        let index = self.map.get(bytes).copied();
        #[cfg(test)]
        {
            if index.is_some() {
                self.hits = self.hits.saturating_add(1);
            } else {
                self.misses = self.misses.saturating_add(1);
            }
        }
        let index = index?;
        self.fast[slot] = index;
        Some(self.entries[usize::from(index)].outcome.as_result())
    }
    fn insert(&mut self, bytes: [u8; 32], outcome: PublicKeyParseOutcome) {
        if self.entries.len() >= PUBLIC_KEY_PARSE_CACHE_LIMIT {
            self.clear();
        }
        let index = u16::try_from(self.entries.len()).expect("bounded public-key parse cache");
        self.entries.push(PublicKeyParseEntry { bytes, outcome });
        self.map.insert(bytes, index);
        self.fast[public_key_parse_fast_index(&bytes)] = index;
        #[cfg(test)]
        {
            self.inserts = self.inserts.saturating_add(1);
        }
    }
    fn clear(&mut self) {
        self.fast.fill(EMPTY_PARSE_SLOT);
        self.map.clear();
        self.entries.clear();
    }
    #[cfg(test)]
    fn reset(&mut self) {
        self.clear();
        self.hits = 0;
        self.misses = 0;
        self.inserts = 0;
    }
    #[cfg(test)]
    fn stats(&self) -> PublicKeyParseCacheStats {
        PublicKeyParseCacheStats {
            hits: self.hits,
            misses: self.misses,
            inserts: self.inserts,
        }
    }
}
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PublicKeyParseCacheStats {
    hits: usize,
    misses: usize,
    inserts: usize,
}
#[inline]
fn public_key_parse_fast_index(bytes: &[u8; 32]) -> usize {
    let a = u64_from_le_chunk(bytes, 0);
    let b = u64_from_le_chunk(bytes, 8);
    let c = u64_from_le_chunk(bytes, 16);
    let d = u64_from_le_chunk(bytes, 24);
    let mixed = a ^ b.rotate_left(17) ^ c.rotate_left(31) ^ d.rotate_left(47);
    masked_cache_index(mixed, PUBLIC_KEY_PARSE_FAST_CACHE_SIZE)
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct VerifyOkExactEntry {
    pk: [u8; 32],
    message: [u8; 32],
    signature: [u8; 64],
}
#[derive(Clone, Copy, Default)]
struct VerifyOkExactBucket {
    primary: Option<VerifyOkExactEntry>,
    secondary: Option<VerifyOkExactEntry>,
}
impl VerifyOkExactBucket {
    fn contains(&self, key: &VerifyOkExactEntry) -> bool {
        self.primary.is_some_and(|entry| entry == *key)
            || self.secondary.is_some_and(|entry| entry == *key)
    }
    fn insert(&mut self, entry: VerifyOkExactEntry) {
        if self.contains(&entry) {
            return;
        }
        if self.primary.is_none() {
            self.primary = Some(entry);
            return;
        }
        if self.secondary.is_none() {
            self.secondary = Some(entry);
            return;
        }
        self.secondary = self.primary;
        self.primary = Some(entry);
    }
}
struct VerifyOkCache {
    exact: Option<Box<[VerifyOkExactBucket]>>,
    map: Option<HashSet<[u8; 32]>>,
}
impl VerifyOkCache {
    fn new() -> Self {
        Self {
            exact: None,
            map: None,
        }
    }
    fn contains_exact_32(&self, pk: &PublicKey, message: &[u8], signature: &[u8]) -> bool {
        let Some(key) = exact_verify_key(pk, message, signature) else {
            return false;
        };
        self.exact.as_ref().is_some_and(|cache| {
            cache[verify_ok_exact_index(&key.pk, &key.message, &key.signature)].contains(&key)
        })
    }
    fn insert_exact_32(&mut self, pk: &PublicKey, message: &[u8], signature: &[u8]) -> bool {
        let Some(entry) = exact_verify_key(pk, message, signature) else {
            return false;
        };
        let slot = verify_ok_exact_index(&entry.pk, &entry.message, &entry.signature);
        let cache = self.exact.get_or_insert_with(|| {
            vec![VerifyOkExactBucket::default(); VERIFY_OK_EXACT_CACHE_SIZE].into_boxed_slice()
        });
        cache[slot].insert(entry);
        true
    }
    fn contains(&self, key: &[u8; 32]) -> bool {
        self.map.as_ref().is_some_and(|cache| cache.contains(key))
    }
    fn insert(&mut self, key: [u8; 32]) {
        let cache = self
            .map
            .get_or_insert_with(|| HashSet::with_capacity(VERIFY_OK_MAP_INITIAL_CAPACITY));
        if cache.len() >= VERIFY_OK_CACHE_LIMIT {
            // Simple bounded cache: clear rather than paying LRU bookkeeping cost.
            cache.clear();
        }
        cache.insert(key);
    }
    #[cfg(test)]
    fn general_cache_allocated(&self) -> bool {
        self.map.is_some()
    }
    #[cfg(test)]
    fn exact_cache_allocated(&self) -> bool {
        self.exact.is_some()
    }
}
#[inline]
fn exact_verify_key(
    pk: &PublicKey,
    message: &[u8],
    signature: &[u8],
) -> Option<VerifyOkExactEntry> {
    let message: [u8; 32] = message.try_into().ok()?;
    let signature: [u8; 64] = signature.try_into().ok()?;
    Some(VerifyOkExactEntry {
        pk: pk.to_bytes(),
        message,
        signature,
    })
}
#[inline]
fn verify_ok_exact_index(pk: &[u8; 32], message: &[u8; 32], signature: &[u8; 64]) -> usize {
    let pk_a = u64_from_le_chunk(pk, 0);
    let pk_b = u64_from_le_chunk(pk, 24);
    let msg_a = u64_from_le_chunk(message, 0);
    let msg_b = u64_from_le_chunk(message, 24);
    let sig_a = u64_from_le_chunk(signature, 0);
    let sig_b = u64_from_le_chunk(signature, 24);
    let sig_c = u64_from_le_chunk(signature, 56);
    let mixed = pk_a
        ^ pk_b.rotate_left(7)
        ^ msg_a.rotate_left(19)
        ^ msg_b.rotate_left(29)
        ^ sig_a.rotate_left(41)
        ^ sig_b.rotate_left(53)
        ^ sig_c.rotate_left(61);
    masked_cache_index(mixed, VERIFY_OK_EXACT_CACHE_SIZE)
}
thread_local! {
    static PUBLIC_KEY_PARSE_CACHE: RefCell<PublicKeyParseCache> = RefCell::new(PublicKeyParseCache::new());
    static VERIFY_OK_CACHE: RefCell<VerifyOkCache> = RefCell::new(VerifyOkCache::new());
    #[cfg(test)]
    static VERIFY_OK_CACHE_KEY_CALLS: RefCell<usize> = const { RefCell::new(0) };
    #[cfg(test)]
    static ED25519_SIGNATURE_PARSE_CALLS: RefCell<usize> = const { RefCell::new(0) };
    #[cfg(test)]
    static ED25519_UNCACHED_BATCH_VERIFY_CALLS: RefCell<usize> = const { RefCell::new(0) };
    #[cfg(test)]
    static PUBLIC_KEY_PARSE_CACHE_CONSULTED: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}
#[cfg(test)]
fn reset_public_key_parse_cache_for_tests() {
    PUBLIC_KEY_PARSE_CACHE.with(|cache| cache.borrow_mut().reset());
}
#[cfg(test)]
fn public_key_parse_cache_stats_for_tests() -> PublicKeyParseCacheStats {
    PUBLIC_KEY_PARSE_CACHE.with(|cache| cache.borrow().stats())
}
#[cfg(test)]
fn public_key_parse_cache_consulted_for_tests() -> bool {
    PUBLIC_KEY_PARSE_CACHE_CONSULTED.with(core::cell::Cell::get)
}
#[cfg(test)]
fn reset_verify_ok_cache_for_tests() {
    VERIFY_OK_CACHE.with(|cache| *cache.borrow_mut() = VerifyOkCache::new());
    VERIFY_OK_CACHE_KEY_CALLS.with(|calls| *calls.borrow_mut() = 0);
}
#[cfg(test)]
fn verify_ok_cache_key_calls_for_tests() -> usize {
    VERIFY_OK_CACHE_KEY_CALLS.with(|calls| *calls.borrow())
}
#[cfg(test)]
fn verify_ok_general_cache_allocated_for_tests() -> bool {
    VERIFY_OK_CACHE.with(|cache| cache.borrow().general_cache_allocated())
}
#[cfg(test)]
fn verify_ok_exact_cache_allocated_for_tests() -> bool {
    VERIFY_OK_CACHE.with(|cache| cache.borrow().exact_cache_allocated())
}
#[cfg(test)]
fn reset_batch_cache_counters_for_tests() {
    ED25519_SIGNATURE_PARSE_CALLS.with(|calls| *calls.borrow_mut() = 0);
    ED25519_UNCACHED_BATCH_VERIFY_CALLS.with(|calls| *calls.borrow_mut() = 0);
}
#[cfg(test)]
fn signature_parse_calls_for_tests() -> usize {
    ED25519_SIGNATURE_PARSE_CALLS.with(|calls| *calls.borrow())
}
#[cfg(test)]
fn uncached_batch_verify_calls_for_tests() -> usize {
    ED25519_UNCACHED_BATCH_VERIFY_CALLS.with(|calls| *calls.borrow())
}
fn verify_ok_cache_key(pk: &PublicKey, message: &[u8], signature: &[u8]) -> [u8; 32] {
    #[cfg(test)]
    VERIFY_OK_CACHE_KEY_CALLS.with(|calls| {
        let mut calls = calls.borrow_mut();
        *calls = (*calls).saturating_add(1);
    });
    let pk_bytes = pk.to_bytes();
    let mut h = Blake2b::<U32>::new();
    h.update(b"iroha:ed25519:verify_ok_cache:v1");
    h.update(pk_bytes);
    h.update(message);
    h.update(signature);
    h.finalize().into()
}
pub(crate) fn remember_verify_ok(pk: &PublicKey, message: &[u8], signature: &[u8]) {
    VERIFY_OK_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !cache.insert_exact_32(pk, message, signature) {
            cache.insert(verify_ok_cache_key(pk, message, signature));
        }
    });
}
pub(crate) fn is_verify_ok_cached(pk: &PublicKey, message: &[u8], signature: &[u8]) -> bool {
    if signature.len() != ed25519_dalek::SIGNATURE_LENGTH {
        return false;
    }
    VERIFY_OK_CACHE.with(|cache| {
        let cache = cache.borrow();
        if message.len() == 32 {
            return cache.contains_exact_32(pk, message, signature);
        }
        cache.contains(&verify_ok_cache_key(pk, message, signature))
    })
}
fn ed25519_seed_from_material(seed: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    if seed.len() == 32 {
        out.as_mut().copy_from_slice(seed);
        return out;
    }
    let mut digest = Sha256::digest(seed);
    out.as_mut().copy_from_slice(&digest);
    digest.zeroize();
    out
}
fn validate_ed25519_seed_not_all_zero(seed: &[u8; 32]) -> Result<(), ParseError> {
    if seed.iter().all(|&byte| byte == 0) {
        return Err(ParseError::Invalid(
            "ed25519 private key seed material must not be all zero".to_string(),
        ));
    }
    Ok(())
}
/// Canonical, non-identity Ed25519 public key in the prime-order subgroup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ed25519ParsedPublicKey(PublicKey);

impl Ed25519ParsedPublicKey {
    pub(crate) fn parse_cached(bytes: &[u8]) -> Result<Self, ParseError> {
        Ed25519Sha512::parse_public_key(bytes).map(Self)
    }

    /// Raw canonical Ed25519 public-key bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    pub(crate) fn as_dalek(&self) -> &PublicKey {
        &self.0
    }

    fn verification_point(&self) -> ValidatedPublicPoint<'_> {
        ValidatedPublicPoint {
            bytes: self.as_bytes(),
            point: self.0.to_edwards(),
        }
    }

    pub(crate) fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), Error> {
        if is_verify_ok_cached(&self.0, message, signature) {
            return Ok(());
        }
        // The ordinary API reports a parse error for incorrect signature length.
        let parsed =
            Signature::try_from(signature).map_err(|e| ParseError::Invalid(e.to_string()))?;
        self.verification_point()
            .verify_equation::<false, true>(message, &parsed)?;
        remember_verify_ok(&self.0, message, signature);
        Ok(())
    }

    #[cfg(test)]
    fn verify_uncached(&self, message: &[u8], signature: &[u8]) -> Result<(), Error> {
        let parsed = Signature::try_from(signature).map_err(|_| Error::BadSignature)?;
        self.verification_point()
            .verify_equation::<false, false>(message, &parsed)
    }

    /// Verify the only uncached tuple left in a deterministic batch.
    pub(crate) fn verify_batch_singleton(
        &self,
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), Error> {
        let parsed = Signature::try_from(signature).map_err(|_| Error::BadSignature)?;
        self.verification_point()
            .verify_equation::<true, true>(message, &parsed)?;
        remember_verify_ok(&self.0, message, signature);
        Ok(())
    }
}

/// The first 128-bit weight of ed25519-dalek 3.0.0's singleton batch transcript.
/// Keep field framing, deterministic RNG finalization, and the single 16-byte
/// draw in sync with its `batch.rs` and `batch/transcript.rs`.
#[cfg(feature = "ecc-batch")]
fn singleton_weight(hram: &[u8; 64], s: &[u8; 32]) -> u128 {
    use strobe_rs::{SecParam, Strobe};

    let mut transcript = Strobe::new(b"Merlin v1.0", SecParam::B128);
    for (label, value) in [
        (
            b"dom-sep".as_slice(),
            b"ed25519 batch verification".as_slice(),
        ),
        (b"hram".as_slice(), hram.as_slice()),
        (b"sig.s".as_slice(), s.as_slice()),
    ] {
        transcript.meta_ad(label, false);
        let len = u32::try_from(value.len()).expect("fixed transcript field length fits in u32");
        transcript.meta_ad(&len.to_le_bytes(), true);
        transcript.ad(value, false);
    }
    transcript.meta_ad(b"rng", false);
    transcript.key(&[0; 32], false);
    let mut weight = [0; 16];
    transcript.meta_ad(&16_u32.to_le_bytes(), false);
    transcript.prf(&mut weight, false);
    u128::from_le_bytes(weight)
}

/// For an admissible R, the residual is in the prime-order subgroup. A nonzero
/// weight cannot annihilate a nonzero residual. A zero weight still requires
/// canonical, nonidentity, prime-order R, as in the multi-signature parser.
#[cfg(feature = "ecc-batch")]
fn singleton_mismatch_is_valid(weight: u128, r: &[u8; 32]) -> bool {
    weight == 0 && strict_point::is_strict_encoding(r)
}

/// The admitted point and its original canonical encoding, borrowed for one
/// equation. Only the strict parser and an already admitted key construct it.
struct ValidatedPublicPoint<'a> {
    bytes: &'a [u8; 32],
    point: EdwardsPoint,
}

struct EquationTerms {
    challenge: curve25519_dalek::scalar::Scalar,
    scalar: curve25519_dalek::scalar::Scalar,
    #[cfg(feature = "ecc-batch")]
    digest: [u8; 64],
}

impl ValidatedPublicPoint<'_> {
    /// Derive the strict equation, retaining the full digest for the
    /// deterministic singleton weight. Individual proofs never use that weight.
    fn equation_terms(
        &self,
        message: &[u8],
        signature: &Signature,
    ) -> Result<EquationTerms, Error> {
        use curve25519_dalek::{scalar::Scalar, traits::Identity};
        use sha2::Sha512;

        // A and B belong to the prime-order subgroup, so [s]B - [k]A does too.
        // Comparing its canonical encoding to the supplied R bytes proves that R
        // is canonical and belongs to that same subgroup.
        // Identity is the only small-order point in this subgroup and needs an
        // explicit exclusion even when the equation holds. The batch parser
        // validates each R separately before the combined equation.
        if signature.r_bytes() == CompressedEdwardsY::identity().as_bytes() {
            return Err(Error::BadSignature);
        }
        let scalar = Option::<Scalar>::from(Scalar::from_canonical_bytes(*signature.s_bytes()))
            .ok_or(Error::BadSignature)?;
        let digest: [u8; 64] = Sha512::new()
            .chain_update(signature.r_bytes())
            .chain_update(self.bytes)
            .chain_update(message)
            .finalize()
            .into();
        let challenge = Scalar::from_bytes_mod_order_wide(&digest);
        Ok(EquationTerms {
            challenge,
            scalar,
            #[cfg(feature = "ecc-batch")]
            digest,
        })
    }

    fn verify_equation<const BATCH_SINGLETON: bool, const REUSE_KEY: bool>(
        &self,
        message: &[u8],
        signature: &Signature,
    ) -> Result<(), Error> {
        let EquationTerms {
            challenge,
            scalar,
            #[cfg(feature = "ecc-batch")]
            digest,
        } = self.equation_terms(message, signature)?;
        let matches = if REUSE_KEY {
            comb::matches(
                self.bytes,
                &self.point,
                &challenge,
                &scalar,
                signature.r_bytes(),
            )
        } else {
            comb::matches_direct(&self.point, &challenge, &scalar, signature.r_bytes())
        };
        if matches {
            return Ok(());
        }
        #[cfg(feature = "ecc-batch")]
        if BATCH_SINGLETON
            && singleton_mismatch_is_valid(
                singleton_weight(&digest, signature.s_bytes()),
                signature.r_bytes(),
            )
        {
            return Ok(());
        }
        Err(Error::BadSignature)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Ed25519Sha512;
impl Ed25519Sha512 {
    #[cfg(test)]
    pub fn keypair(option: KeyGenOption<PrivateKey>) -> (PublicKey, PrivateKey) {
        match option {
            #[cfg(feature = "rand")]
            KeyGenOption::Random => Self::random_keypair().expect("random key generation"),
            KeyGenOption::UseSeed(seed) => {
                Self::keypair_from_seed(seed).expect("seeded key generation")
            }
            KeyGenOption::FromPrivateKey(key) => (key.verifying_key(), key),
        }
    }
    pub(crate) fn keypair_from_seed(mut seed: Vec<u8>) -> Result<(PublicKey, PrivateKey), Error> {
        let seed_bytes = ed25519_seed_from_material(&seed);
        seed.zeroize();
        validate_ed25519_seed_not_all_zero(&seed_bytes)
            .map_err(|err| Error::KeyGen(err.to_string()))?;
        let key = PrivateKey::from_bytes(&seed_bytes);
        Ok((key.verifying_key(), key))
    }
    #[cfg(feature = "rand")]
    pub(crate) fn random_keypair() -> Result<(PublicKey, PrivateKey), Error> {
        let key = Self::random_private_key_from_rng(&mut SysRng)?;
        Ok((key.verifying_key(), key))
    }
    #[cfg(feature = "rand")]
    fn random_private_key_from_rng<R>(rng: &mut R) -> Result<PrivateKey, Error>
    where
        R: TryCryptoRng,
    {
        let mut seed = Zeroizing::new([0u8; 32]);
        rng.try_fill_bytes(seed.as_mut())
            .map_err(|err| Error::KeyGen(format!("Ed25519 OS RNG failed: {err}")))?;
        validate_ed25519_seed_not_all_zero(&seed).map_err(|err| Error::KeyGen(err.to_string()))?;
        Ok(PrivateKey::from_bytes(&seed))
    }
    pub fn parse_public_key(payload: &[u8]) -> Result<PublicKey, ParseError> {
        let bytes = public_key::array(payload).map_err(KeyRejection::into_parse_error)?;
        #[cfg(test)]
        PUBLIC_KEY_PARSE_CACHE_CONSULTED.with(|consulted| consulted.set(true));
        if let Some(result) = PUBLIC_KEY_PARSE_CACHE.with(|cache| cache.borrow_mut().get(bytes)) {
            return result.map_err(KeyRejection::into_parse_error);
        }
        let result = public_key::parse_array(bytes);
        let outcome = match &result {
            Ok(key) => PublicKeyParseOutcome::valid(*key),
            Err(err) => PublicKeyParseOutcome::invalid(*err),
        };
        PUBLIC_KEY_PARSE_CACHE.with(|cache| cache.borrow_mut().insert(*bytes, outcome));
        result.map_err(KeyRejection::into_parse_error)
    }
    /// Validate key bytes without recompressing the point into a dalek key.
    pub(crate) fn validate_public_key_uncached(payload: &[u8]) -> Result<(), KeyRejection> {
        public_key::validate(public_key::array(payload)?)
    }
    #[cfg(test)]
    pub(crate) fn parse_public_key_uncached(
        payload: &[u8],
    ) -> Result<Ed25519ParsedPublicKey, KeyRejection> {
        public_key::parse_array(public_key::array(payload)?).map(Ed25519ParsedPublicKey)
    }
    pub fn parse_private_key(payload: &[u8]) -> Result<PrivateKey, ParseError> {
        match payload.len() {
            32 => {
                let mut seed = Zeroizing::new([0u8; 32]);
                seed.as_mut().copy_from_slice(payload);
                validate_ed25519_seed_not_all_zero(&seed)?;
                Ok(PrivateKey::from_bytes(&seed))
            }
            64 => {
                let mut seed = Zeroizing::new([0u8; 32]);
                seed.as_mut().copy_from_slice(&payload[..32]);
                validate_ed25519_seed_not_all_zero(&seed)?;
                let mut public = [0u8; 32];
                public.copy_from_slice(&payload[32..]);
                let signing_key = PrivateKey::from_bytes(&seed);
                if signing_key.verifying_key().to_bytes() != public {
                    return Err(ParseError::Invalid(
                        "ed25519 private key payload has mismatched public key".to_string(),
                    ));
                }
                Ok(signing_key)
            }
            len => Err(ParseError::Invalid(format!(
                "the payload size is incorrect: expected 32 or 64, but got {len}"
            ))),
        }
    }
    pub fn sign(message: &[u8], sk: &PrivateKey) -> Vec<u8> {
        sk.sign(message).to_bytes().to_vec()
    }
    /// Parse the strict key before checking the detached signature, preserving
    /// the original rejection and bypassing the ordinary caches for admission.
    pub(crate) fn verify_uncached_with_strict_key(
        message: &[u8],
        signature: &[u8],
        key_payload: &[u8],
    ) -> Result<(), UncachedRejection> {
        #[cfg(all(
            feature = "ed25519-native",
            any(target_arch = "aarch64", target_arch = "x86_64")
        ))]
        // Graviola's debug CPU probes allocate while checking environment overrides.
        // Use the stack-only strict equation below for borrowed admission in debug builds.
        if !cfg!(debug_assertions) && native::available() {
            return native::verify_borrowed(key_payload, signature, message);
        }
        let key = public_key::parse(key_payload).map_err(UncachedRejection::Key)?;
        let parsed = Signature::try_from(signature).map_err(|_| UncachedRejection::Signature)?;
        key.verify_equation::<false, false>(message, &parsed)
            .map_err(|_| UncachedRejection::Signature)
    }
    /// Deterministic batch verification helper using already parsed public keys.
    ///
    /// Under `ecc-batch`, this calls dalek's transcript-derived deterministic batch verifier.
    /// Without `ecc-batch`, it verifies each tuple independently in input order.
    pub fn verify_batch_preparsed_deterministic(
        messages: &[&[u8]],
        signatures: &[&[u8]],
        public_keys: &[Ed25519ParsedPublicKey],
    ) -> Result<(), Error> {
        crate::ed25519_verify_batch_preparsed_deterministic(messages, signatures, public_keys)
    }
    pub(crate) fn parse_signature(signature: &[u8]) -> Result<Signature, Error> {
        #[cfg(test)]
        ED25519_SIGNATURE_PARSE_CALLS.with(|calls| {
            let mut calls = calls.borrow_mut();
            *calls = (*calls).saturating_add(1);
        });
        let parsed = Signature::try_from(signature).map_err(|_| Error::BadSignature)?;
        if strict_point::is_strict_encoding(parsed.r_bytes()) {
            Ok(parsed)
        } else {
            Err(Error::BadSignature)
        }
    }
    pub(crate) fn verify_batch_preparsed_signatures_uncached(
        messages: &[&[u8]],
        parsed_signatures: &[Signature],
        public_keys: &[PublicKey],
    ) -> Result<(), Error> {
        #[cfg(test)]
        ED25519_UNCACHED_BATCH_VERIFY_CALLS.with(|calls| {
            let mut calls = calls.borrow_mut();
            *calls = (*calls).saturating_add(1);
        });
        #[cfg(feature = "ecc-batch")]
        ed25519_dalek::verify_batch(messages, parsed_signatures, public_keys)
            .map_err(|_| Error::BadSignature)?;
        #[cfg(not(feature = "ecc-batch"))]
        for ((message, signature), public_key) in messages
            .iter()
            .zip(parsed_signatures.iter())
            .zip(public_keys.iter())
        {
            public_key
                .verify_strict(message, signature)
                .map_err(|_| Error::BadSignature)?;
        }
        for ((message, signature), public_key) in messages
            .iter()
            .zip(parsed_signatures.iter())
            .zip(public_keys.iter())
        {
            remember_verify_ok(public_key, message, &signature.to_bytes());
        }
        Ok(())
    }
    /// Deterministic batch verification helper.
    ///
    /// Parses public keys once, then delegates to [`Self::verify_batch_preparsed_deterministic`].
    /// Under `ecc-batch`, this uses dalek's true deterministic batch verifier.
    /// Without `ecc-batch`, this retains the ordered per-signature fallback.
    /// Returns `Err(Error::BadSignature)` when input is empty or lengths mismatch.
    pub fn verify_batch_deterministic(
        messages: &[&[u8]],
        signatures: &[&[u8]],
        public_keys: &[&[u8]],
    ) -> Result<(), Error> {
        if messages.is_empty()
            || !(messages.len() == signatures.len() && signatures.len() == public_keys.len())
        {
            return Err(Error::BadSignature);
        }
        let parsed_public_keys = public_keys
            .iter()
            .map(|public_key| {
                Ed25519ParsedPublicKey::parse_cached(public_key).map_err(|_| Error::BadSignature)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Self::verify_batch_preparsed_deterministic(messages, signatures, &parsed_public_keys)
    }
}
#[cfg(test)]
mod test {
    use self::Ed25519Sha512;
    use super::*;
    use crate::{
        Algorithm, Error, KeyGenOption, PrivateKey as CryptoPrivateKey,
        PublicKey as CryptoPublicKey, secrecy::Secret, signature::ed25519,
    };
    use curve25519_dalek::{
        edwards::{CompressedEdwardsY, EdwardsPoint},
        scalar::Scalar,
        traits::{Identity, IsIdentity},
    };
    use ed25519_dalek::Verifier;
    #[cfg(feature = "crypto-parity-tests")]
    use openssl::{
        pkey::{Id, PKey, Private, Public},
        sign::{Signer, Verifier as OpenSslVerifier},
    };
    #[cfg(feature = "ecc-batch")]
    use rand::{Rng, SeedableRng, rngs::StdRng};
    #[cfg(feature = "rand")]
    use rand_core::TryRng;
    use sha2::{Digest, Sha256, Sha512};
    fn verify(message: &[u8], signature: &[u8], key: &PublicKey) -> Result<(), Error> {
        Ed25519ParsedPublicKey::parse_cached(key.as_bytes())
            .map_err(|_| Error::BadSignature)?
            .verify(message, signature)
    }

    const MESSAGE_1: &[u8] = b"This is a dummy message for use with tests";
    const SIGNATURE_1: &str = "451b5b8e8725321541954997781de51f4142e4a56bab68d24f6a6b92615de5eefb74134138315859a32c7cf5fe5a488bc545e2e08e5eedfd1fb10188d532d808";
    const PRIVATE_KEY: &str = "1c1179a560d092b90458fe6ab8291215a427fcd6b3927cb240701778ef552019";
    const PUBLIC_KEY: &str = "27c96646f2d4632d4fc241f84cbc427fbc3ecaa95becba55088d6c7b81fc5bbf";
    #[test]
    fn rfc8032_empty_message_matches_signing_and_both_single_verifiers() {
        // RFC 8032 section 7.1, test 1.
        let seed =
            hex_literal::hex!("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let key =
            hex_literal::hex!("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let expected = hex_literal::hex!(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155
             5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        );
        let signer = PrivateKey::from_bytes(&seed);
        assert_eq!(signer.verifying_key().as_bytes(), &key);
        assert_eq!(Ed25519Sha512::sign(b"", &signer), expected);
        let parsed = Ed25519ParsedPublicKey::parse_cached(&key).unwrap();
        parsed.verify(b"", &expected).unwrap();
        crate::verify_ed25519_signature_borrowed(&key, &expected, b"").unwrap();
    }

    #[cfg(feature = "ecc-batch")]
    #[test]
    fn singleton_weight_matches_dalek_transcript_vectors() {
        // Generated by ed25519-dalek 3.0.0's Transcript, ZeroRng and gen_u128
        // with the hram and sig.s fields below, before any scalar reduction.
        for (hram, s, expected) in [
            ([0; 64], [0; 32], 0x17a7_4b73_b482_d5f9_c011_f0b0_8552_8f21),
            (
                core::array::from_fn(|i| i as u8),
                core::array::from_fn(|i| 31 - i as u8),
                0xb47a_6eb9_fbbc_505c_2a69_f414_4474_f153,
            ),
            (
                [0xff; 64],
                [0x51; 32],
                0xc0fd_8743_a6bb_6437_f714_1621_4bfd_a946,
            ),
        ] {
            assert_eq!(singleton_weight(&hram, &s), expected);
        }
    }

    #[cfg(feature = "ecc-batch")]
    #[test]
    fn singleton_zero_weight_still_requires_strict_r() {
        use curve25519_dalek::constants::{ED25519_BASEPOINT_POINT, EIGHT_TORSION};

        let valid = ED25519_BASEPOINT_POINT.compress().to_bytes();
        assert!(singleton_mismatch_is_valid(0, &valid));
        for nonzero in [1, 8, u128::MAX] {
            assert!(!singleton_mismatch_is_valid(nonzero, &valid));
        }
        for r in [
            EIGHT_TORSION[0].compress().to_bytes(),
            EIGHT_TORSION[1].compress().to_bytes(),
            (ED25519_BASEPOINT_POINT + EIGHT_TORSION[1])
                .compress()
                .to_bytes(),
            [0xff; 32],
        ] {
            assert!(!singleton_mismatch_is_valid(0, &r));
        }
    }

    #[test]
    fn strict_single_verification_excludes_identity_even_when_the_equation_holds() {
        use curve25519_dalek::constants::ED25519_BASEPOINT_COMPRESSED;

        // With A = B and R = identity, choosing s = H(R || A || M) satisfies
        // the uncofactored equation exactly. Only the non-identity rule rejects it.
        let message = b"strict identity boundary";
        let key = ED25519_BASEPOINT_COMPRESSED.to_bytes();
        let identity = CompressedEdwardsY::identity().to_bytes();
        let scalar = Scalar::from_hash(
            Sha512::new()
                .chain_update(identity)
                .chain_update(key)
                .chain_update(message),
        );
        let signature = Signature::from_components(identity, scalar.to_bytes());
        let public = Ed25519ParsedPublicKey::parse_cached(&key).unwrap();
        public.as_dalek().verify(message, &signature).unwrap();
        assert_eq!(
            public.verify(message, &signature.to_bytes()),
            Err(Error::BadSignature)
        );
        assert_eq!(
            public.verify_uncached(message, &signature.to_bytes()),
            Err(Error::BadSignature)
        );
    }

    #[test]
    fn uncached_verification_matches_strict_dalek_without_rejection_allocations() {
        for seed in 1..=4 {
            let signer = PrivateKey::from_bytes(&[seed; 32]);
            let public = signer.verifying_key();
            let validated = Ed25519ParsedPublicKey::parse_cached(public.as_bytes()).unwrap();
            let message = [seed + 1; 37];
            let signature = signer.sign(&message).to_bytes();
            let mut cases = vec![signature.to_vec(), vec![], vec![0; 64], vec![0; 65]];
            for index in 0..signature.len() {
                let mut corrupted = signature;
                corrupted[index] ^= 0x80;
                cases.push(corrupted.to_vec());
            }
            for candidate in &cases {
                for input in [&message[..], &b"wrong message"[..]] {
                    let expected = Ed25519Sha512::parse_signature(candidate)
                        .is_ok_and(|parsed| public.verify_strict(input, &parsed).is_ok());
                    let observed = crate::test_allocations::without_allocations(|| {
                        validated.verify_uncached(input, candidate)
                    });
                    assert_eq!(observed.is_ok(), expected);
                }
            }
        }
    }
    /// The strict relation previously spelled with dalek's constant-time torsion
    /// ladder and a compress round trip for `R`, followed by dalek's `verify_strict`.
    fn reference_strict_r(signature: &[u8]) -> bool {
        let Some(r_bytes) = signature
            .get(..32)
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        else {
            return false;
        };
        let Some(r_point) = CompressedEdwardsY(r_bytes).decompress() else {
            return false;
        };
        !(r_point.is_small_order()
            || !r_point.is_torsion_free()
            || r_point.compress().as_bytes() != &r_bytes)
    }
    fn reference_strict_verify(message: &[u8], signature: &[u8], public: &PublicKey) -> bool {
        let Ok(parsed) = Signature::try_from(signature) else {
            return false;
        };
        reference_strict_r(signature) && public.verify_strict(message, &parsed).is_ok()
    }
    /// A key with a torsion component and a signature whose `R` carries torsion but
    /// satisfies the plain verification equation, which only the strict `R` relation rejects.
    fn torsion_key_and_equation_satisfying_signature() -> (PublicKey, Vec<u8>, [u8; 64]) {
        use curve25519_dalek::constants::{ED25519_BASEPOINT_POINT, EIGHT_TORSION};
        let secret = Scalar::from(0x1234_5678_u64);
        let public_point = ED25519_BASEPOINT_POINT * secret + EIGHT_TORSION[1];
        let public = PublicKey::from(public_point);
        for nonce in 1_u64..4096 {
            if nonce % 8 == 0 {
                continue;
            }
            let torsion = EIGHT_TORSION[usize::try_from(nonce % 8).expect("index fits")];
            let r_point = ED25519_BASEPOINT_POINT * Scalar::from(nonce) + torsion;
            let message = nonce.to_le_bytes().to_vec();
            let challenge = Scalar::from_hash(
                Sha512::new()
                    .chain_update(r_point.compress().as_bytes())
                    .chain_update(public.as_bytes())
                    .chain_update(&message),
            );
            let s = Scalar::from(nonce) + challenge * secret;
            // [s]B - [k]A = [nonce]B - [k]T must equal R, so the torsion parts must match.
            if ED25519_BASEPOINT_POINT * s - public_point * challenge == r_point {
                let mut signature = [0_u8; 64];
                signature[..32].copy_from_slice(r_point.compress().as_bytes());
                signature[32..].copy_from_slice(s.as_bytes());
                return (public, message, signature);
            }
        }
        panic!("no equation-satisfying torsion signature found");
    }
    #[test]
    fn strict_verification_matches_reference_on_torsion_and_encoding_mutations() {
        use curve25519_dalek::constants::EIGHT_TORSION;
        let mut fixtures = Vec::new();
        for seed in 1..=3_u8 {
            let signer = PrivateKey::from_bytes(&[seed; 32]);
            let message = vec![seed; 32];
            let signature = signer.sign(&message).to_bytes();
            fixtures.push((signer.verifying_key(), message, signature));
        }
        let (torsion_public, torsion_message, torsion_signature) =
            torsion_key_and_equation_satisfying_signature();
        assert!(
            torsion_public
                .verify_strict(&torsion_message, &Signature::from_bytes(&torsion_signature))
                .is_ok(),
            "dalek's strict relation alone accepts the torsion R"
        );
        fixtures.push((torsion_public, torsion_message, torsion_signature));
        for (public, message, signature) in &fixtures {
            let r_point = CompressedEdwardsY(signature[..32].try_into().expect("R bytes"))
                .decompress()
                .expect("fixture R decompresses");
            let mut cases = vec![*signature];
            let mut with_r = |r_bytes: [u8; 32]| {
                let mut candidate = *signature;
                candidate[..32].copy_from_slice(&r_bytes);
                cases.push(candidate);
                candidate[31] ^= 0x80;
                cases.push(candidate);
            };
            for torsion in EIGHT_TORSION {
                with_r((r_point + torsion).compress().to_bytes());
                with_r(torsion.compress().to_bytes());
            }
            for low in 0xed..=0xff_u8 {
                let mut noncanonical = [0xff; 32];
                noncanonical[0] = low;
                noncanonical[31] = 0x7f;
                with_r(noncanonical);
            }
            let mut y_one = [0_u8; 32];
            y_one[0] = 1;
            with_r(y_one);
            for index in (0..64).step_by(3) {
                let mut candidate = *signature;
                candidate[index] ^= 1 << (index % 8);
                cases.push(candidate);
            }
            let mut high_s = *signature;
            high_s[63] |= 0x10;
            cases.push(high_s);
            for candidate in &cases {
                assert_eq!(
                    Ed25519Sha512::parse_signature(candidate).is_ok(),
                    reference_strict_r(candidate),
                    "strict R parse differs for {candidate:02x?}"
                );
                for input in [message.as_slice(), b"another message".as_slice()] {
                    let key = Ed25519Sha512::parse_public_key_uncached(public.as_bytes());
                    let expected = public.to_edwards().is_torsion_free()
                        && reference_strict_verify(input, candidate, public);
                    assert_eq!(
                        key.is_ok_and(|key| key.verify_uncached(input, candidate).is_ok()),
                        expected,
                        "uncached verdict differs for {candidate:02x?}"
                    );
                    assert_eq!(
                        verify(input, candidate, public).is_ok(),
                        expected,
                        "cached verdict differs for {candidate:02x?}"
                    );
                }
            }
        }
    }
    #[cfg(feature = "crypto-parity-tests")]
    fn openssl_public_key(pk: &ed25519::PublicKey) -> PKey<Public> {
        PKey::public_key_from_raw_bytes(pk.as_bytes(), Id::ED25519).expect("openssl public key")
    }
    #[cfg(feature = "crypto-parity-tests")]
    fn openssl_private_key(sk: &ed25519::PrivateKey) -> PKey<Private> {
        PKey::private_key_from_raw_bytes(&sk.to_bytes(), Id::ED25519).expect("openssl private key")
    }
    fn key_pair_factory() -> (ed25519::PublicKey, ed25519::PrivateKey) {
        Ed25519Sha512::keypair(KeyGenOption::FromPrivateKey(
            Ed25519Sha512::parse_private_key(&hex::decode(PRIVATE_KEY).unwrap()).unwrap(),
        ))
    }
    const ED25519_SMALL_ORDER_POINT: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const ED25519_NON_CANONICAL_IDENTITY: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    const ED25519_NON_CANONICAL_NON_SMALL_ORDER_POINT: [u8; 32] = [
        0xf0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    const ED25519_INVALID_ENCODING: [u8; 32] = [0x02; 32];
    fn mixed_torsion_public_key() -> [u8; 32] {
        (curve25519_dalek::constants::ED25519_BASEPOINT_POINT
            + curve25519_dalek::constants::EIGHT_TORSION[1])
            .compress()
            .to_bytes()
    }
    #[cfg(feature = "rand")]
    struct FixedTryRng {
        byte: u8,
    }
    #[cfg(feature = "rand")]
    impl TryRng for FixedTryRng {
        type Error = core::convert::Infallible;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Ok(u32::from_le_bytes([self.byte; 4]))
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Ok(u64::from_le_bytes([self.byte; 8]))
        }
        fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
            dest.fill(self.byte);
            Ok(())
        }
    }
    #[cfg(feature = "rand")]
    impl TryCryptoRng for FixedTryRng {}
    #[test]
    #[cfg(feature = "rand")]
    fn create_new_keys() {
        let (p, s) = Ed25519Sha512::keypair(KeyGenOption::Random);
        println!("{s:?}");
        println!("{p:?}");
    }
    #[test]
    #[cfg(feature = "rand")]
    fn try_keypair_random_signs_and_verifies() {
        let (pk, sk) = Ed25519Sha512::random_keypair().expect("checked random keypair");
        let message = b"ed25519 checked random keypair";
        let signature = Ed25519Sha512::sign(message, &sk);
        verify(message, &signature, &pk).expect("signature verifies");
    }
    #[cfg(feature = "rand")]
    #[test]
    fn random_private_key_from_rng_rejects_all_zero_seed_material() {
        let mut rng = FixedTryRng { byte: 0 };
        assert!(matches!(
            Ed25519Sha512::random_private_key_from_rng(&mut rng),
            Err(Error::KeyGen(message)) if message.contains("all zero")
        ));
    }
    #[cfg(feature = "rand")]
    #[test]
    fn random_private_key_from_rng_accepts_nonzero_seed_material() {
        let mut rng = FixedTryRng { byte: 0x42 };
        let signing_key = Ed25519Sha512::random_private_key_from_rng(&mut rng)
            .expect("nonzero Ed25519 random seed material must produce a key");
        assert_eq!(signing_key.to_bytes(), [0x42; 32]);
    }
    #[test]
    fn ed25519_load_keys() {
        let (p1, s1) = key_pair_factory();
        assert_eq!(
            CryptoPrivateKey(Box::new(Secret::new(crate::PrivateKeyInner::Ed25519(s1)))),
            CryptoPrivateKey::from_hex(Algorithm::Ed25519, PRIVATE_KEY).unwrap()
        );
        assert_eq!(
            CryptoPublicKey::from_bytes(Algorithm::Ed25519, p1.as_bytes()).unwrap(),
            CryptoPublicKey::from_hex(Algorithm::Ed25519, PUBLIC_KEY).unwrap()
        );
    }
    #[test]
    fn ed25519_verify() {
        let (p, _) = key_pair_factory();
        verify(MESSAGE_1, hex::decode(SIGNATURE_1).unwrap().as_slice(), &p).unwrap();
        // Check if signatures produced here can be verified by OpenSSL.
        #[cfg(feature = "crypto-parity-tests")]
        {
            let signature = hex::decode(SIGNATURE_1).unwrap();
            let openssl_pk = openssl_public_key(&p);
            let mut verifier = OpenSslVerifier::new_without_digest(&openssl_pk).unwrap();
            assert!(verifier.verify_oneshot(&signature, MESSAGE_1).unwrap());
        }
    }
    #[test]
    fn ed25519_verify_ok_cache_separates_message_and_signature() {
        let (pk, sk) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(
            b"iroha:test:ed25519:ed25519_verify_ok_cache_separates_message_and_signature".to_vec(),
        ));
        let msg1 = b"ed25519 verify-ok-cache msg1";
        let msg2 = b"ed25519 verify-ok-cache msg2";
        let sig1 = Ed25519Sha512::sign(msg1, &sk);
        let sig2 = Ed25519Sha512::sign(msg2, &sk);
        verify(msg1, &sig1, &pk).expect("valid signature 1");
        assert!(
            verify(msg1, &sig2, &pk).is_err(),
            "cache must not mix distinct signatures"
        );
        verify(msg2, &sig2, &pk).expect("valid signature 2");
        assert!(
            verify(msg2, &sig1, &pk).is_err(),
            "cache must not mix distinct messages"
        );
        // Exercise cached hit path.
        verify(msg1, &sig1, &pk).expect("cached signature 1");
    }
    #[test]
    fn ed25519_verify_ok_cache_skips_blake2_for_transaction_hash_messages() {
        reset_verify_ok_cache_for_tests();
        let (pk, sk) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(vec![0x41; 32]));
        let message = [0x5A; 32];
        let signature = Ed25519Sha512::sign(&message, &sk);
        assert!(
            !verify_ok_exact_cache_allocated_for_tests(),
            "thread-local exact cache must start allocation-free"
        );
        verify(&message, &signature, &pk).expect("valid signature");
        assert_eq!(verify_ok_cache_key_calls_for_tests(), 0);
        assert!(
            verify_ok_exact_cache_allocated_for_tests(),
            "a successful exact verification should allocate the bounded cache"
        );
        assert!(
            !verify_ok_general_cache_allocated_for_tests(),
            "32-byte transaction hashes should only use the exact verify cache"
        );
        verify(&message, &signature, &pk).expect("exact cache hit");
        assert_eq!(verify_ok_cache_key_calls_for_tests(), 0);
        assert!(
            !verify_ok_general_cache_allocated_for_tests(),
            "exact cache hits must not allocate the generic verify cache"
        );
    }
    #[test]
    fn ed25519_exact_verify_cache_has_bounded_lazy_footprint() {
        reset_verify_ok_cache_for_tests();
        assert!(!verify_ok_exact_cache_allocated_for_tests());
        let bytes = core::mem::size_of::<VerifyOkExactBucket>()
            .checked_mul(VERIFY_OK_EXACT_CACHE_SIZE)
            .expect("exact-cache footprint fits usize");
        assert!(
            bytes <= 2 * 1024 * 1024,
            "per-thread exact cache footprint grew beyond 2 MiB: {bytes} bytes"
        );
        assert_eq!(
            VERIFY_OK_EXACT_CACHE_SIZE * 2,
            VERIFY_OK_CACHE_LIMIT,
            "two-entry buckets must preserve the configured entry budget"
        );
    }
    #[test]
    fn ed25519_verify_ok_cache_keeps_general_message_lookup() {
        reset_verify_ok_cache_for_tests();
        let (pk, sk) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(vec![0x42; 32]));
        let message = b"general ed25519 cache lookup";
        let signature = Ed25519Sha512::sign(message, &sk);
        verify(message, &signature, &pk).expect("valid signature");
        let after_insert = verify_ok_cache_key_calls_for_tests();
        assert!(after_insert > 0);
        assert!(
            verify_ok_general_cache_allocated_for_tests(),
            "non-32-byte messages should allocate the generic verify cache"
        );
        verify(message, &signature, &pk).expect("hash cache hit");
        assert!(verify_ok_cache_key_calls_for_tests() > after_insert);
    }
    #[test]
    fn ed25519_cache_indexes_stay_within_cache_masks() {
        let pk = [0xFF; 32];
        let message = [0xA5; 32];
        let signature = [0x5A; 64];
        assert!(public_key_parse_fast_index(&pk) < PUBLIC_KEY_PARSE_FAST_CACHE_SIZE);
        assert!(verify_ok_exact_index(&pk, &message, &signature) < VERIFY_OK_EXACT_CACHE_SIZE);
    }
    #[test]
    fn ed25519_masked_cache_index_is_total() {
        assert_eq!(masked_cache_index(u64::MAX, 0), 0);
        assert_eq!(masked_cache_index(u64::MAX, 3), 0);
        assert_eq!(
            masked_cache_index(u64::MAX, PUBLIC_KEY_PARSE_FAST_CACHE_SIZE),
            PUBLIC_KEY_PARSE_FAST_CACHE_SIZE - 1
        );
        assert_eq!(
            masked_cache_index(u64::MAX, VERIFY_OK_EXACT_CACHE_SIZE),
            VERIFY_OK_EXACT_CACHE_SIZE - 1
        );
    }
    #[test]
    fn ed25519_u64_from_le_chunk_is_total() {
        let mut bytes = [0u8; 10];
        let value = 0x0807_0605_0403_0201u64;
        bytes[1..9].copy_from_slice(&value.to_le_bytes());
        assert_eq!(u64_from_le_chunk(&bytes, 1), value);
        assert_eq!(u64_from_le_chunk(&bytes, 3), 0);
        assert_eq!(u64_from_le_chunk(&bytes, usize::MAX), 0);
    }
    #[test]
    fn ed25519_exact_verify_cache_keeps_two_colliding_entries() {
        use std::collections::HashMap as StdHashMap;
        reset_verify_ok_cache_for_tests();
        let mut seen = StdHashMap::<usize, (Vec<u8>, Vec<u8>, PublicKey)>::new();
        let ((msg_a, sig_a, pk_a), (msg_b, sig_b, pk_b), slot) = (1u32..4096)
            .find_map(|idx| {
                let mut secret_seed = [0u8; 32];
                secret_seed[..4].copy_from_slice(&idx.to_le_bytes());
                secret_seed[4..8].copy_from_slice(&idx.rotate_left(13).to_le_bytes());
                let (public_key, private_key) =
                    Ed25519Sha512::keypair(KeyGenOption::UseSeed(secret_seed.to_vec()));
                let mut message = [0u8; 32];
                message[..4].copy_from_slice(&idx.to_le_bytes());
                message[4..8].copy_from_slice(&idx.rotate_left(7).to_le_bytes());
                message[8..12].copy_from_slice(&idx.rotate_left(19).to_le_bytes());
                let signature = Ed25519Sha512::sign(&message, &private_key);
                let signature_bytes: [u8; 64] =
                    signature.as_slice().try_into().expect("signature length");
                let slot = verify_ok_exact_index(public_key.as_bytes(), &message, &signature_bytes);
                let current = (message.to_vec(), signature, public_key);
                seen.insert(slot, current.clone())
                    .map(|previous| (previous, current, slot))
            })
            .expect("deterministic fixture should find an exact-cache collision");
        verify(&msg_a, &sig_a, &pk_a).expect("first collision tuple verifies");
        verify(&msg_b, &sig_b, &pk_b).expect("second collision tuple verifies");
        assert_eq!(
            verify_ok_exact_index(
                pk_a.as_bytes(),
                msg_a.as_slice().try_into().expect("message length"),
                sig_a.as_slice().try_into().expect("signature length"),
            ),
            slot
        );
        assert_eq!(
            verify_ok_exact_index(
                pk_b.as_bytes(),
                msg_b.as_slice().try_into().expect("message length"),
                sig_b.as_slice().try_into().expect("signature length"),
            ),
            slot
        );
        assert!(
            is_verify_ok_cached(&pk_a, &msg_a, &sig_a),
            "first colliding exact-cache entry should survive the second insert"
        );
        assert!(
            is_verify_ok_cached(&pk_b, &msg_b, &sig_b),
            "second colliding exact-cache entry should be cached"
        );
        reset_batch_cache_counters_for_tests();
        let messages = [msg_a.as_slice(), msg_b.as_slice()];
        let signatures = [sig_a.as_slice(), sig_b.as_slice()];
        let public_keys =
            [pk_a, pk_b].map(|key| Ed25519ParsedPublicKey::parse_cached(key.as_bytes()).unwrap());
        Ed25519Sha512::verify_batch_preparsed_deterministic(&messages, &signatures, &public_keys)
            .expect("colliding all-cached batch verifies");
        assert_eq!(signature_parse_calls_for_tests(), 0);
        assert_eq!(uncached_batch_verify_calls_for_tests(), 0);
    }
    #[test]
    fn parse_public_key_uses_thread_local_cache_for_valid_keys() {
        reset_public_key_parse_cache_for_tests();
        let (pk, _) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(
            b"iroha:test:ed25519:parse_public_key_uses_thread_local_cache_for_valid_keys".to_vec(),
        ));
        let bytes = pk.to_bytes();
        let first = Ed25519Sha512::parse_public_key(&bytes).expect("first parse succeeds");
        assert!(public_key_parse_cache_consulted_for_tests());
        assert_eq!(first.to_bytes(), bytes);
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 0,
                misses: 1,
                inserts: 1,
            }
        );
        let second = Ed25519Sha512::parse_public_key(&bytes).expect("cached parse succeeds");
        assert_eq!(second.to_bytes(), bytes);
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 1,
                misses: 1,
                inserts: 1,
            }
        );
    }
    #[cfg(feature = "json")]
    #[test]
    fn attacker_decode_and_bounded_reencode_never_consult_parse_cache() {
        std::thread::spawn(|| {
            assert!(!public_key_parse_cache_consulted_for_tests());
            let encoded =
                "\"ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4\"";
            let key: CryptoPublicKey =
                norito::json::from_str(encoded).expect("canonical public-key JSON");
            assert!(!public_key_parse_cache_consulted_for_tests());
            let bounded = norito::json::to_json_bounded(&key, encoded.len())
                .expect("direct bounded public-key writer");
            assert_eq!(bounded, encoded);
            assert!(!public_key_parse_cache_consulted_for_tests());
        })
        .join()
        .expect("fresh cache-observation thread");
    }
    #[test]
    fn parse_public_key_cache_stores_non_canonical_rejections() {
        reset_public_key_parse_cache_for_tests();
        let first = Ed25519Sha512::parse_public_key(&ED25519_NON_CANONICAL_IDENTITY)
            .expect_err("non-canonical public key must be rejected");
        let second = Ed25519Sha512::parse_public_key(&ED25519_NON_CANONICAL_IDENTITY)
            .expect_err("cached non-canonical public key must be rejected");
        assert_eq!(first, second);
        assert!(
            matches!(&second, ParseError::Invalid(reason) if reason.contains("non-canonical")),
            "unexpected error: {second:?}"
        );
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 1,
                misses: 1,
                inserts: 1,
            }
        );
    }
    #[test]
    fn parse_public_key_cache_stores_weak_key_rejections() {
        reset_public_key_parse_cache_for_tests();
        let first = Ed25519Sha512::parse_public_key(&ED25519_SMALL_ORDER_POINT)
            .expect_err("weak public key must be rejected");
        let second = Ed25519Sha512::parse_public_key(&ED25519_SMALL_ORDER_POINT)
            .expect_err("cached weak public key must be rejected");
        assert_eq!(first, second);
        assert!(
            matches!(&second, ParseError::Invalid(reason) if reason.contains("small-order")),
            "unexpected error: {second:?}"
        );
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 1,
                misses: 1,
                inserts: 1,
            }
        );
    }
    #[test]
    fn parse_public_key_cache_stores_mixed_torsion_rejections() {
        reset_public_key_parse_cache_for_tests();
        let mixed = mixed_torsion_public_key();
        let first = Ed25519Sha512::parse_public_key(&mixed)
            .expect_err("mixed-torsion public key must be rejected");
        let second = Ed25519Sha512::parse_public_key(&mixed)
            .expect_err("cached mixed-torsion public key must be rejected");
        assert_eq!(first, second);
        assert!(
            matches!(&second, ParseError::Invalid(reason) if reason.contains("prime-order subgroup")),
            "unexpected error: {second:?}"
        );
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 1,
                misses: 1,
                inserts: 1,
            }
        );
    }
    #[test]
    fn parse_public_key_cache_stores_decompression_rejections() {
        reset_public_key_parse_cache_for_tests();
        let first = Ed25519Sha512::parse_public_key(&ED25519_INVALID_ENCODING)
            .expect_err("invalid public key encoding must be rejected");
        let second = Ed25519Sha512::parse_public_key(&ED25519_INVALID_ENCODING)
            .expect_err("cached invalid public key encoding must be rejected");
        assert_eq!(first, second);
        assert!(
            matches!(&second, ParseError::Invalid(reason) if reason.contains("invalid ed25519 public key encoding")),
            "unexpected error: {second:?}"
        );
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 1,
                misses: 1,
                inserts: 1,
            }
        );
    }
    #[test]
    fn typed_decode_rejections_preserve_public_categories_and_precedence() {
        let mixed = mixed_torsion_public_key();
        for (bytes, reason) in [
            (&[][..], KeyRejection::Length(0)),
            (&[0; 31][..], KeyRejection::Length(31)),
            (&[0; 32][..], KeyRejection::AllZero),
            (&ED25519_INVALID_ENCODING[..], KeyRejection::Encoding),
            (
                &ED25519_NON_CANONICAL_IDENTITY[..],
                KeyRejection::NonCanonical,
            ),
            (&ED25519_SMALL_ORDER_POINT[..], KeyRejection::SmallOrder),
            (&mixed[..], KeyRejection::Torsion),
        ] {
            assert_eq!(
                Ed25519Sha512::parse_public_key_uncached(bytes).unwrap_err(),
                reason
            );
            for _ in 0..2 {
                assert_eq!(
                    Ed25519Sha512::parse_public_key(bytes).unwrap_err(),
                    reason.into_parse_error()
                );
            }
        }
    }
    #[test]
    fn parse_public_key_cache_does_not_store_wrong_lengths() {
        reset_public_key_parse_cache_for_tests();
        for _ in 0..2 {
            let err = Ed25519Sha512::parse_public_key(&[])
                .expect_err("wrong-length public key must be rejected");
            assert!(
                err.to_string().contains("expected 32, but got 0"),
                "unexpected error: {err:?}"
            );
        }
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats::default()
        );
    }
    #[test]
    fn public_key_parse_cache_keeps_izanami_sized_working_set() {
        let mut cache = PublicKeyParseCache::new();
        for idx in 0..20_000u64 {
            let mut bytes = [0u8; 32];
            bytes[..8].copy_from_slice(&idx.to_le_bytes());
            cache.insert(
                bytes,
                PublicKeyParseOutcome::invalid(KeyRejection::Encoding),
            );
        }
        assert_eq!(cache.map.len(), 20_000);
        let mut first = [0u8; 32];
        first[..8].copy_from_slice(&0u64.to_le_bytes());
        assert!(cache.get(&first).is_some());
    }
    #[test]
    fn public_key_parse_cache_reuses_the_same_decoded_key_after_a_collision() {
        let mut cache = PublicKeyParseCache::new();
        let (key, _) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(vec![7; 32]));
        let bytes = key.to_bytes();
        let mut colliding = bytes;
        colliding[0] ^= 1;
        colliding[13] ^= 0x80;
        assert_eq!(
            public_key_parse_fast_index(&bytes),
            public_key_parse_fast_index(&colliding)
        );
        cache.insert(bytes, PublicKeyParseOutcome::valid(key));
        cache.insert(
            colliding,
            PublicKeyParseOutcome::invalid(KeyRejection::Encoding),
        );
        // Alternating these forces a map hit and fast-slot replacement every time.
        crate::test_allocations::without_allocations(|| {
            for _ in 0..3 {
                assert_eq!(cache.get(&bytes), Some(Ok(key)));
                assert_eq!(cache.get(&colliding), Some(Err(KeyRejection::Encoding)));
            }
        });
    }
    #[test]
    fn public_key_parse_cache_clears_both_indices_before_reusing_an_entry() {
        let mut cache = PublicKeyParseCache::new();
        assert_eq!(std::mem::size_of_val(&*cache.fast), 32 * 1024);
        assert_eq!(cache.map.capacity(), 0);
        assert_eq!(cache.entries.capacity(), 0);
        for idx in 0..=PUBLIC_KEY_PARSE_CACHE_LIMIT {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&(idx as u64).to_le_bytes());
            cache.insert(
                bytes,
                PublicKeyParseOutcome::invalid(KeyRejection::Encoding),
            );
        }
        let mut last = [0; 32];
        last[..8].copy_from_slice(&(PUBLIC_KEY_PARSE_CACHE_LIMIT as u64).to_le_bytes());
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.map.len(), 1);
        assert!(cache.get(&[0; 32]).is_none());
        assert_eq!(cache.get(&last), Some(Err(KeyRejection::Encoding)));
    }
    #[test]
    fn ordinary_verification_and_explicit_parse_share_the_decoded_key() {
        reset_public_key_parse_cache_for_tests();
        let (key, _) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(vec![7; 32]));
        let public = CryptoPublicKey(crate::PublicKeyCompact::new(
            Algorithm::Ed25519,
            key.as_bytes(),
        ));
        for _ in 0..2 {
            let material = crate::signature::public_key_material_cached(&public).unwrap();
            assert!(matches!(
                material,
                crate::PublicKeyMaterial::Decoded(crate::PublicKeyFull::Ed25519(full))
                    if full.as_bytes() == key.as_bytes()
            ));
        }
        assert_eq!(
            Ed25519Sha512::parse_public_key(key.as_bytes()).unwrap(),
            key
        );
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 2,
                misses: 1,
                inserts: 1,
            }
        );
    }
    #[test]
    fn public_key_parse_fast_slot_collision_compares_full_key_bytes() {
        let mut cache = PublicKeyParseCache::new();
        let first = [0u8; 32];
        let mut colliding = [0u8; 32];
        colliding[0] = 1;
        // `b.rotate_left(17)` maps bit 47 to bit 0, cancelling the first
        // chunk's low bit while retaining distinct full key bytes.
        colliding[13] = 0x80;
        assert_ne!(first, colliding);
        assert_eq!(
            public_key_parse_fast_index(&first),
            public_key_parse_fast_index(&colliding)
        );
        cache.insert(first, PublicKeyParseOutcome::invalid(KeyRejection::AllZero));
        assert!(
            cache.get(&colliding).is_none(),
            "a colliding fast slot must not return another key's negative verdict"
        );
        cache.insert(
            colliding,
            PublicKeyParseOutcome::invalid(KeyRejection::Encoding),
        );
        assert_eq!(
            cache
                .get(&first)
                .expect("first exact entry remains present")
                .expect_err("first entry is a cached rejection"),
            KeyRejection::AllZero
        );
        assert_eq!(
            cache
                .get(&colliding)
                .expect("second exact entry is present")
                .expect_err("second entry is a cached rejection"),
            KeyRejection::Encoding
        );
    }
    #[test]
    fn public_key_compact_to_full_ed25519_uses_parse_cache() {
        reset_public_key_parse_cache_for_tests();
        let (pk, _) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(vec![0x6A; 32]));
        let public_key = CryptoPublicKey(crate::PublicKeyCompact::new(
            Algorithm::Ed25519,
            pk.as_bytes(),
        ));
        let compact = public_key.0.clone();
        let first = crate::PublicKeyMaterial::try_from(&compact).expect("compact key converts");
        match first {
            crate::PublicKeyMaterial::Decoded(crate::PublicKeyFull::Ed25519(parsed)) => {
                assert_eq!(parsed.as_bytes(), pk.as_bytes())
            }
            _ => panic!("compact Ed25519 key converted to a non-Ed25519 full key"),
        }
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 0,
                misses: 1,
                inserts: 1,
            }
        );
        let second = crate::PublicKeyMaterial::try_from(&compact).expect("compact key converts");
        match second {
            crate::PublicKeyMaterial::Decoded(crate::PublicKeyFull::Ed25519(parsed)) => {
                assert_eq!(parsed.as_bytes(), pk.as_bytes())
            }
            _ => panic!("compact Ed25519 key converted to a non-Ed25519 full key"),
        }
        assert_eq!(
            public_key_parse_cache_stats_for_tests(),
            PublicKeyParseCacheStats {
                hits: 1,
                misses: 1,
                inserts: 1,
            }
        );
    }
    #[cfg(feature = "ecc-batch")]
    #[test]
    fn deterministic_batch_verification_respects_seed_and_order() {
        let mut rng = StdRng::seed_from_u64(0x0BAD_5EED);
        let mut triples: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> = Vec::new();
        for idx in 0..4u8 {
            let label = format!("batch-message-{idx}");
            let mut seed = [0u8; 32];
            rng.fill_bytes(&mut seed);
            let (pk, sk) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(seed.to_vec()));
            let sig = Ed25519Sha512::sign(label.as_bytes(), &sk);
            triples.push((label.into_bytes(), sig, pk.to_bytes().to_vec()));
        }
        let msg_refs: Vec<&[u8]> = triples.iter().map(|(m, _, _)| m.as_slice()).collect();
        let sig_refs: Vec<&[u8]> = triples.iter().map(|(_, s, _)| s.as_slice()).collect();
        let pk_refs: Vec<&[u8]> = triples.iter().map(|(_, _, p)| p.as_slice()).collect();
        // Baseline passes through the deterministic verifier.
        Ed25519Sha512::verify_batch_deterministic(&msg_refs, &sig_refs, &pk_refs)
            .expect("baseline batch verification");
        // Order should not affect outcome because verification is per-signature.
        triples.reverse();
        let msgs_rev: Vec<&[u8]> = triples.iter().map(|(m, _, _)| m.as_slice()).collect();
        let sigs_rev: Vec<&[u8]> = triples.iter().map(|(_, s, _)| s.as_slice()).collect();
        let pks_rev: Vec<&[u8]> = triples.iter().map(|(_, _, p)| p.as_slice()).collect();
        Ed25519Sha512::verify_batch_deterministic(
            msgs_rev.as_slice(),
            sigs_rev.as_slice(),
            pks_rev.as_slice(),
        )
        .expect("reordered batch verification");
        // Tampering any signature must fail deterministically for every seed.
        let mut tampered = triples.clone();
        tampered[1].1[0] ^= 0x55;
        let err = Ed25519Sha512::verify_batch_deterministic(
            tampered
                .iter()
                .map(|(m, _, _)| m.as_slice())
                .collect::<Vec<_>>()
                .as_slice(),
            tampered
                .iter()
                .map(|(_, s, _)| s.as_slice())
                .collect::<Vec<_>>()
                .as_slice(),
            tampered
                .iter()
                .map(|(_, _, p)| p.as_slice())
                .collect::<Vec<_>>()
                .as_slice(),
        );
        assert!(matches!(err, Err(Error::BadSignature)));
    }
    #[test]
    fn ed25519_sign() {
        let (p, s) = key_pair_factory();
        let sig = Ed25519Sha512::sign(MESSAGE_1, &s);
        verify(MESSAGE_1, &sig, &p).unwrap();
        assert_eq!(sig.len(), ed25519_dalek::SIGNATURE_LENGTH);
        assert_eq!(hex::encode(sig.as_slice()), SIGNATURE_1);
        // Check if OpenSSL signs the message and this module still can verify it.
        #[cfg(feature = "crypto-parity-tests")]
        {
            let openssl_sk = openssl_private_key(&s);
            let mut signer = Signer::new_without_digest(&openssl_sk).unwrap();
            let signature = signer.sign_oneshot_to_vec(MESSAGE_1).unwrap();
            verify(MESSAGE_1, &signature, &p).unwrap();
        }
    }
    #[test]
    fn invalid_parse_size_does_not_panic() {
        // passing an empty slice (or some other slice that is not appropriately sized) should not cause a panic
        // an error should be returned
        let err = Ed25519Sha512::parse_public_key(&[]).unwrap_err();
        assert_eq!(
            err,
            ParseError::Invalid(
                "the payload size is incorrect: expected 32, but got 0".to_string()
            )
        );
        let err = Ed25519Sha512::parse_private_key(&[1, 2, 3]).unwrap_err();
        assert_eq!(
            err,
            ParseError::Invalid(
                "the payload size is incorrect: expected 32 or 64, but got 3".to_string()
            )
        );
    }
    #[test]
    fn seeded_keypair_uses_seed_bytes() {
        let seed = [0x11; 32];
        let (pk, sk) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(seed.to_vec()));
        let expected = PrivateKey::from_bytes(&seed);
        assert_eq!(sk.to_bytes(), expected.to_bytes());
        assert_eq!(pk.to_bytes(), expected.verifying_key().to_bytes());
    }
    #[test]
    fn seeded_keypair_hashes_non_32_seed() {
        let seed = b"iroha-ed25519-seed";
        let (pk, sk) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(seed.to_vec()));
        let digest = Sha256::digest(seed);
        let mut derived = [0u8; 32];
        derived.copy_from_slice(&digest);
        let expected = PrivateKey::from_bytes(&derived);
        assert_eq!(sk.to_bytes(), expected.to_bytes());
        assert_eq!(pk.to_bytes(), expected.verifying_key().to_bytes());
    }
    #[test]
    fn try_keypair_rejects_all_zero_seed_material() {
        let err = Ed25519Sha512::keypair_from_seed(vec![0u8; 32])
            .expect_err("all-zero seed material must fail");
        assert!(matches!(
            err,
            Error::KeyGen(message) if message.contains("all zero")
        ));
    }
    #[test]
    fn parse_private_key_accepts_seed_or_keypair_bytes() {
        let seed = [0x42; 32];
        let signing_key = PrivateKey::from_bytes(&seed);
        let public = signing_key.verifying_key().to_bytes();
        let seed_parsed = Ed25519Sha512::parse_private_key(&seed).expect("seed parse");
        assert_eq!(seed_parsed.to_bytes(), signing_key.to_bytes());
        let mut keypair_bytes = [0u8; 64];
        keypair_bytes[..32].copy_from_slice(&seed);
        keypair_bytes[32..].copy_from_slice(&public);
        let keypair_parsed =
            Ed25519Sha512::parse_private_key(&keypair_bytes).expect("keypair parse");
        assert_eq!(keypair_parsed.to_bytes(), signing_key.to_bytes());
    }
    #[test]
    fn parse_private_key_rejects_all_zero_seed_material() {
        let err = Ed25519Sha512::parse_private_key(&[0u8; 32])
            .expect_err("all-zero seed material must fail");
        assert!(
            err.to_string().contains("all zero"),
            "unexpected error for all-zero seed: {err:?}"
        );
    }
    #[test]
    fn parse_private_key_rejects_all_zero_keypair_seed_material() {
        let zero_seed = [0u8; 32];
        let signing_key = PrivateKey::from_bytes(&zero_seed);
        let mut keypair_bytes = [0u8; 64];
        keypair_bytes[32..].copy_from_slice(&signing_key.verifying_key().to_bytes());
        let err = Ed25519Sha512::parse_private_key(&keypair_bytes)
            .expect_err("all-zero keypair seed material must fail");
        assert!(
            err.to_string().contains("all zero"),
            "unexpected error for all-zero keypair seed: {err:?}"
        );
    }
    #[test]
    fn parse_private_key_rejects_mismatched_keypair_bytes() {
        let seed = [0x01; 32];
        let signing_key = PrivateKey::from_bytes(&seed);
        let mut keypair_bytes = [0u8; 64];
        keypair_bytes[..32].copy_from_slice(&seed);
        keypair_bytes[32..].copy_from_slice(&signing_key.verifying_key().to_bytes());
        keypair_bytes[63] ^= 0x01;
        let err = Ed25519Sha512::parse_private_key(&keypair_bytes).unwrap_err();
        assert!(
            err.to_string().contains("mismatched public key"),
            "unexpected error: {err:?}"
        );
    }
    #[test]
    fn parse_public_key_rejects_small_order() {
        let err = Ed25519Sha512::parse_public_key(&ED25519_SMALL_ORDER_POINT).unwrap_err();
        assert!(
            err.to_string().contains("small-order"),
            "unexpected error: {err:?}"
        );
    }
    #[test]
    fn parse_public_key_rejects_mixed_torsion_point() {
        let mixed = mixed_torsion_public_key();
        let err = Ed25519Sha512::parse_public_key(&mixed).unwrap_err();
        assert!(
            err.to_string().contains("prime-order subgroup"),
            "unexpected error: {err:?}"
        );
    }
    #[test]
    fn parse_public_key_rejects_all_zero_material() {
        let err = Ed25519Sha512::parse_public_key(&[0u8; 32]).unwrap_err();
        assert!(
            err.to_string().contains("all zero"),
            "unexpected error: {err:?}"
        );
    }
    #[test]
    fn parse_public_key_rejects_non_canonical_encoding() {
        let err = Ed25519Sha512::parse_public_key(&ED25519_NON_CANONICAL_IDENTITY).unwrap_err();
        assert!(
            err.to_string().contains("non-canonical"),
            "unexpected error: {err:?}"
        );
    }
    #[test]
    fn parse_public_key_rejects_non_canonical_non_small_order_encoding() {
        let err = Ed25519Sha512::parse_public_key(&ED25519_NON_CANONICAL_NON_SMALL_ORDER_POINT)
            .unwrap_err();
        assert!(
            err.to_string().contains("non-canonical"),
            "unexpected error: {err:?}"
        );
    }
    #[test]
    fn cached_and_uncached_public_key_validation_are_equivalent() {
        let (valid, _) = key_pair_factory();
        let mixed = mixed_torsion_public_key();
        let cases: &[&[u8]] = &[
            valid.as_bytes(),
            &[],
            &[0_u8; 32],
            &ED25519_NON_CANONICAL_IDENTITY,
            &ED25519_SMALL_ORDER_POINT,
            &mixed,
        ];
        for payload in cases {
            assert_eq!(
                Ed25519Sha512::parse_public_key(payload).is_ok(),
                Ed25519Sha512::parse_public_key_uncached(payload).is_ok(),
                "cached and decode-only validation diverged for {payload:02x?}"
            );
        }
    }
    #[test]
    fn batch_verify_two_signatures_deterministic() {
        use crate::rng::rng_from_seed_slice;
        let mut rng1 = rng_from_seed_slice(b"ed25519 batch verification key one");
        let sk1 = PrivateKey::from(ed25519_dalek::SigningKey::generate(&mut rng1));
        let pk1 = sk1.verifying_key();
        let mut rng2 = rng_from_seed_slice(b"ed25519 batch verification key two");
        let sk2 = PrivateKey::from(ed25519_dalek::SigningKey::generate(&mut rng2));
        let pk2 = sk2.verifying_key();
        let m1 = b"msg1".as_ref();
        let m2 = b"msg2".as_ref();
        let s1 = Ed25519Sha512::sign(m1, &sk1);
        let s2 = Ed25519Sha512::sign(m2, &sk2);
        let msgs: [&[u8]; 2] = [m1, m2];
        let sigs: [&[u8]; 2] = [s1.as_slice(), s2.as_slice()];
        let pks_arr: [&[u8]; 2] = [pk1.as_bytes(), pk2.as_bytes()];
        Ed25519Sha512::verify_batch_deterministic(&msgs, &sigs, &pks_arr).expect("batch verify ok");
        // Order invariance: reverse input order; per-signature verification is order-independent
        let msgs_r: [&[u8]; 2] = [m2, m1];
        let sigs_r: [&[u8]; 2] = [s2.as_slice(), s1.as_slice()];
        let pks_r_arr: [&[u8]; 2] = [pk2.as_bytes(), pk1.as_bytes()];
        Ed25519Sha512::verify_batch_deterministic(&msgs_r, &sigs_r, &pks_r_arr)
            .expect("batch verify ok rev");
    }
    fn ed25519_batch_fixture() -> Vec<(Vec<u8>, Vec<u8>, PublicKey)> {
        (0u8..5)
            .map(|idx| {
                let seed = [idx.saturating_add(1); 32];
                let (pk, sk) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(seed.to_vec()));
                let message = format!("ed25519-batch-message-{idx}").into_bytes();
                let signature = Ed25519Sha512::sign(&message, &sk);
                (message, signature, pk)
            })
            .collect()
    }
    fn ed25519_hash_message_batch_fixture() -> Vec<(Vec<u8>, Vec<u8>, PublicKey)> {
        (0u8..5)
            .map(|idx| {
                let seed = [idx.saturating_add(11); 32];
                let (pk, sk) = Ed25519Sha512::keypair(KeyGenOption::UseSeed(seed.to_vec()));
                let message = vec![idx; 32];
                let signature = Ed25519Sha512::sign(&message, &sk);
                (message, signature, pk)
            })
            .collect()
    }
    #[test]
    fn ed25519_batch_preparsed_valid_and_reordered_inputs_pass() {
        let triples = ed25519_batch_fixture();
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .map(|(_, _, key)| Ed25519ParsedPublicKey::parse_cached(key.as_bytes()).unwrap())
            .collect::<Vec<_>>();
        Ed25519Sha512::verify_batch_preparsed_deterministic(&messages, &signatures, &public_keys)
            .expect("valid preparsed batch");
        let reordered = triples.into_iter().rev().collect::<Vec<_>>();
        let messages = reordered
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = reordered
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = reordered
            .iter()
            .map(|(_, _, key)| Ed25519ParsedPublicKey::parse_cached(key.as_bytes()).unwrap())
            .collect::<Vec<_>>();
        Ed25519Sha512::verify_batch_preparsed_deterministic(&messages, &signatures, &public_keys)
            .expect("reordered valid preparsed batch");
    }
    #[test]
    fn ed25519_batch_preparsed_invalid_signature_rejected() {
        let mut triples = ed25519_batch_fixture();
        triples[2].1[0] ^= 0x80;
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .map(|(_, _, key)| Ed25519ParsedPublicKey::parse_cached(key.as_bytes()).unwrap())
            .collect::<Vec<_>>();
        let err = Ed25519Sha512::verify_batch_preparsed_deterministic(
            &messages,
            &signatures,
            &public_keys,
        )
        .expect_err("tampered signature must fail");
        assert_eq!(err, Error::BadSignature);
    }
    #[test]
    fn parse_signature_rejects_noncanonical_or_small_order_r() {
        let mut small_order = [0u8; ed25519_dalek::SIGNATURE_LENGTH];
        small_order[..32].copy_from_slice(&ED25519_SMALL_ORDER_POINT);
        assert_eq!(
            Ed25519Sha512::parse_signature(&small_order).expect_err("small-order R must fail"),
            Error::BadSignature
        );
        let mut noncanonical = [0u8; ed25519_dalek::SIGNATURE_LENGTH];
        noncanonical[..32].copy_from_slice(&ED25519_NON_CANONICAL_IDENTITY);
        assert_eq!(
            Ed25519Sha512::parse_signature(&noncanonical).expect_err("non-canonical R must fail"),
            Error::BadSignature
        );
    }
    #[test]
    fn ed25519_verify_rejects_noncanonical_or_small_order_r_before_strict_verify() {
        let (public_key, private_key) = key_pair_factory();
        let mut small_order = Ed25519Sha512::sign(MESSAGE_1, &private_key);
        small_order[..32].copy_from_slice(&ED25519_SMALL_ORDER_POINT);
        assert_eq!(
            verify(MESSAGE_1, &small_order, &public_key).expect_err("small-order R must fail"),
            Error::BadSignature
        );
        let mut noncanonical = Ed25519Sha512::sign(MESSAGE_1, &private_key);
        noncanonical[..32].copy_from_slice(&ED25519_NON_CANONICAL_IDENTITY);
        assert_eq!(
            verify(MESSAGE_1, &noncanonical, &public_key).expect_err("noncanonical R must fail"),
            Error::BadSignature
        );
    }
    #[test]
    fn ed25519_batch_rejects_small_order_r_before_batch_backend() {
        reset_batch_cache_counters_for_tests();
        let mut triples = ed25519_batch_fixture();
        triples[0].1[..32].copy_from_slice(&ED25519_SMALL_ORDER_POINT);
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .map(|(_, _, key)| Ed25519ParsedPublicKey::parse_cached(key.as_bytes()).unwrap())
            .collect::<Vec<_>>();
        let err = Ed25519Sha512::verify_batch_preparsed_deterministic(
            &messages,
            &signatures,
            &public_keys,
        )
        .expect_err("small-order R must fail before batch verification");
        assert_eq!(err, Error::BadSignature);
        assert_eq!(
            uncached_batch_verify_calls_for_tests(),
            0,
            "strict R validation must run before the dalek batch backend"
        );
    }
    #[test]
    fn ed25519_batch_rejects_mixed_torsion_r_before_batch_backend() {
        reset_verify_ok_cache_for_tests();
        reset_batch_cache_counters_for_tests();
        let mixed_torsion_r = mixed_torsion_public_key();
        let mixed_torsion_point = CompressedEdwardsY(mixed_torsion_r)
            .decompress()
            .expect("mixed-torsion test point must decompress");
        assert!(!mixed_torsion_point.is_small_order());
        assert!(!mixed_torsion_point.is_torsion_free());
        assert_eq!(mixed_torsion_point.compress().to_bytes(), mixed_torsion_r);

        let mut triples = ed25519_batch_fixture();
        triples[0].1[..32].copy_from_slice(&mixed_torsion_r);
        assert_eq!(
            Ed25519Sha512::parse_signature(&triples[0].1)
                .expect_err("mixed-torsion R must fail parsing"),
            Error::BadSignature
        );
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .map(|(_, _, key)| Ed25519ParsedPublicKey::parse_cached(key.as_bytes()).unwrap())
            .collect::<Vec<_>>();
        let err = Ed25519Sha512::verify_batch_preparsed_deterministic(
            &messages,
            &signatures,
            &public_keys,
        )
        .expect_err("mixed-torsion R must fail before batch verification");
        assert_eq!(err, Error::BadSignature);
        assert_eq!(
            uncached_batch_verify_calls_for_tests(),
            0,
            "strict R validation must run before the dalek batch backend"
        );
        assert!(!is_verify_ok_cached(
            &triples[0].2,
            &triples[0].0,
            &triples[0].1
        ));
        assert_eq!(
            verify(&triples[0].0, &triples[0].1, &triples[0].2)
                .expect_err("mixed-torsion R must also fail strict verification"),
            Error::BadSignature
        );
    }
    #[test]
    fn ed25519_batch_rejects_empty_and_mismatched_inputs() {
        let empty_messages: [&[u8]; 0] = [];
        let empty_signatures: [&[u8]; 0] = [];
        let empty_public_keys: [Ed25519ParsedPublicKey; 0] = [];
        assert_eq!(
            Ed25519Sha512::verify_batch_preparsed_deterministic(
                &empty_messages,
                &empty_signatures,
                &empty_public_keys,
            )
            .expect_err("empty batch must fail"),
            Error::BadSignature
        );
        let triples = ed25519_batch_fixture();
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .take(1)
            .map(|(_, _, key)| Ed25519ParsedPublicKey::parse_cached(key.as_bytes()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            Ed25519Sha512::verify_batch_preparsed_deterministic(
                &messages,
                &signatures,
                &public_keys,
            )
            .expect_err("mismatched batch must fail"),
            Error::BadSignature
        );
    }
    #[test]
    fn ed25519_batch_public_preparsed_api_matches_raw_api() {
        let triples = ed25519_batch_fixture();
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let raw_public_keys = triples
            .iter()
            .map(|(_, _, public_key)| public_key.as_bytes().as_slice())
            .collect::<Vec<_>>();
        let parsed_public_keys = raw_public_keys
            .iter()
            .map(|public_key| crate::ed25519_parse_public_key(public_key).expect("parse key"))
            .collect::<Vec<_>>();
        crate::ed25519_verify_batch_deterministic(&messages, &signatures, &raw_public_keys)
            .expect("raw batch API");
        crate::ed25519_verify_batch_preparsed_deterministic(
            &messages,
            &signatures,
            &parsed_public_keys,
        )
        .expect("preparsed batch API");
        let mut scratch = crate::Ed25519BatchScratch::default();
        crate::ed25519_verify_batch_preparsed_deterministic_with_scratch(
            &messages,
            &signatures,
            &parsed_public_keys,
            &mut scratch,
        )
        .expect("preparsed batch API with scratch");
    }
    #[test]
    fn ed25519_batch_scratch_tracks_only_misses() {
        use crate::{
            Ed25519BatchScratch, KeyPair, Signature as CryptoSignature, ed25519_parse_public_key,
            ed25519_verify_batch_preparsed_deterministic_with_scratch, test_allocations,
        };
        let pair = KeyPair::try_from_seed(vec![79; 32], Algorithm::Ed25519).unwrap();
        let key = ed25519_parse_public_key(pair.public_key().try_to_bytes().unwrap().1).unwrap();
        let hashes = [[1_u8; 32], [2; 32], [3; 32], [4; 32]];
        let proofs =
            hashes.map(|hash| CryptoSignature::try_new(pair.private_key(), &hash).unwrap());
        proofs[0].verify(pair.public_key(), &hashes[0]).unwrap();
        let mut messages = [hashes[0].as_slice(); 256];
        let mut signatures = [proofs[0].payload(); 256];
        let keys = [key; 256];
        let mut scratch = Ed25519BatchScratch::default();

        for single_miss in [false, true] {
            if single_miss {
                messages[135] = &hashes[1];
                signatures[135] = proofs[1].payload();
            }
            test_allocations::without_allocations(|| {
                ed25519_verify_batch_preparsed_deterministic_with_scratch(
                    &messages,
                    &signatures,
                    &keys,
                    &mut scratch,
                )
            })
            .unwrap();
            assert_eq!(scratch.signatures.capacity(), 0);
        }

        messages[135] = &hashes[2];
        reset_batch_cache_counters_for_tests();
        let rejection = test_allocations::without_allocations(|| {
            ed25519_verify_batch_preparsed_deterministic_with_scratch(
                &messages,
                &signatures,
                &keys,
                &mut scratch,
            )
        });
        assert!(matches!(rejection, Err(Error::BadSignature)));
        assert_eq!(uncached_batch_verify_calls_for_tests(), 0);
        assert!(!is_verify_ok_cached(
            key.as_dalek(),
            &hashes[2],
            proofs[1].payload()
        ));
        // The untouched cached tuples stay valid after a singleton mismatch.
        messages[135] = &hashes[1];

        messages[18] = &hashes[2];
        signatures[18] = proofs[2].payload();
        messages[240] = &hashes[3];
        // A strict, correctly encoded signature over a different message.
        signatures[240] = proofs[2].payload();
        assert!(matches!(
            ed25519_verify_batch_preparsed_deterministic_with_scratch(
                &messages,
                &signatures,
                &keys,
                &mut scratch,
            ),
            Err(Error::BadSignature)
        ));
        assert!(!is_verify_ok_cached(
            key.as_dalek(),
            &hashes[2],
            proofs[2].payload()
        ));
        signatures[240] = proofs[3].payload();
        ed25519_verify_batch_preparsed_deterministic_with_scratch(
            &messages,
            &signatures,
            &keys,
            &mut scratch,
        )
        .unwrap();
        assert_eq!(scratch.signatures.len(), 2);
        assert!(scratch.signatures.capacity() < messages.len());
        assert!(scratch.public_keys.capacity() < messages.len());
        assert!(scratch.miss_messages.capacity() < messages.len());
        scratch.clear();
        assert!(
            scratch.signatures.is_empty()
                && scratch.public_keys.is_empty()
                && scratch.miss_messages.is_empty()
        );
    }

    #[test]
    fn ed25519_batch_scratch_refusal_is_local_and_the_bisection_still_finishes() {
        use crate::{
            Ed25519BatchScratch, KeyPair, Signature as CryptoSignature,
            ed25519_first_bad_preparsed_deterministic_with_scratch, ed25519_parse_public_key,
            ed25519_verify_batch_preparsed_deterministic_with_scratch, test_allocations,
        };
        reset_verify_ok_cache_for_tests();
        let pair = KeyPair::try_from_seed(vec![83; 32], Algorithm::Ed25519).unwrap();
        let key = ed25519_parse_public_key(pair.public_key().try_to_bytes().unwrap().1).unwrap();
        let sign = |hash: &[u8; 32]| CryptoSignature::try_new(pair.private_key(), hash).unwrap();
        // Allocate the thread's success cache before any request is refused.
        let warm = [0x5c_u8; 32];
        sign(&warm).verify(pair.public_key(), &warm).unwrap();
        // The first scratch reservation, measured the way the verifier makes it.
        let mut probe = Vec::<ed25519_dalek::Signature>::new();
        probe.try_reserve(1).unwrap();
        let refused = probe.capacity() * core::mem::size_of::<ed25519_dalek::Signature>();
        drop(probe);
        let keys = [key; 4];

        // Four valid, uncached equations: the refused scratch gives no verdict,
        // not a bad signature, and nothing is remembered as verified.
        let hashes = [[21_u8; 32], [22; 32], [23; 32], [24; 32]];
        let proofs = hashes.each_ref().map(sign);
        let messages = hashes.each_ref().map(<[u8; 32]>::as_slice);
        let signatures = proofs.each_ref().map(CryptoSignature::payload);
        let mut scratch = Ed25519BatchScratch::default();
        let refusal = test_allocations::with_allocation_failure(refused, || {
            ed25519_verify_batch_preparsed_deterministic_with_scratch(
                &messages,
                &signatures,
                &keys,
                &mut scratch,
            )
        });
        assert_eq!(refusal, Err(Error::LocalAllocation));
        for (message, signature) in messages.iter().zip(&signatures) {
            assert!(!is_verify_ok_cached(key.as_dalek(), message, signature));
        }
        // Single tuples need no scratch, so the search finishes under the same
        // refusal and establishes that no equation fails.
        let first_bad = test_allocations::with_allocation_failure(refused, || {
            ed25519_first_bad_preparsed_deterministic_with_scratch(
                &messages,
                &signatures,
                &keys,
                &mut scratch,
            )
        });
        assert_eq!(first_bad, None);

        // A real bad equation behind the same refusal is still found at its index.
        let hashes = [[31_u8; 32], [32; 32], [33; 32], [34; 32]];
        let proofs = hashes.each_ref().map(sign);
        let messages = hashes.each_ref().map(<[u8; 32]>::as_slice);
        let mut signatures = proofs.each_ref().map(CryptoSignature::payload);
        // A strict, correctly encoded signature over another message.
        signatures[2] = proofs[3].payload();
        let mut scratch = Ed25519BatchScratch::default();
        let refusal = test_allocations::with_allocation_failure(refused, || {
            ed25519_verify_batch_preparsed_deterministic_with_scratch(
                &messages,
                &signatures,
                &keys,
                &mut scratch,
            )
        });
        assert_eq!(refusal, Err(Error::LocalAllocation));
        let first_bad = test_allocations::with_allocation_failure(refused, || {
            ed25519_first_bad_preparsed_deterministic_with_scratch(
                &messages,
                &signatures,
                &keys,
                &mut scratch,
            )
        });
        assert_eq!(first_bad.map(|(index, _)| index), Some(2));
        // With scratch the same batch reaches its completed verdict.
        assert_eq!(
            ed25519_verify_batch_preparsed_deterministic_with_scratch(
                &messages,
                &signatures,
                &keys,
                &mut scratch,
            ),
            Err(Error::BadSignature)
        );
    }

    #[test]
    fn ed25519_batch_all_cached_skips_signature_parse_and_verifier_setup() {
        reset_verify_ok_cache_for_tests();
        let triples = ed25519_hash_message_batch_fixture();
        for (message, signature, public_key) in &triples {
            verify(message, signature, public_key).expect("seed verify-ok cache");
        }
        reset_batch_cache_counters_for_tests();
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .map(|(_, _, public_key)| {
                crate::ed25519_parse_public_key(public_key.as_bytes()).expect("parse key")
            })
            .collect::<Vec<_>>();
        let mut scratch = crate::Ed25519BatchScratch::default();
        crate::ed25519_verify_batch_preparsed_deterministic_with_scratch(
            &messages,
            &signatures,
            &public_keys,
            &mut scratch,
        )
        .expect("all cached batch verifies");
        assert_eq!(signature_parse_calls_for_tests(), 0);
        assert_eq!(uncached_batch_verify_calls_for_tests(), 0);
    }
    #[test]
    fn ed25519_batch_preparsed_api_parses_only_cache_misses() {
        reset_verify_ok_cache_for_tests();
        let triples = ed25519_hash_message_batch_fixture();
        for (message, signature, public_key) in [0usize, 2]
            .into_iter()
            .map(|idx| (&triples[idx].0, &triples[idx].1, &triples[idx].2))
        {
            verify(message, signature, public_key).expect("seed verify-ok cache");
        }
        reset_batch_cache_counters_for_tests();
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .map(|(_, _, key)| Ed25519ParsedPublicKey::parse_cached(key.as_bytes()).unwrap())
            .collect::<Vec<_>>();
        Ed25519Sha512::verify_batch_preparsed_deterministic(&messages, &signatures, &public_keys)
            .expect("mixed cached batch verifies");
        assert!(
            signature_parse_calls_for_tests() < triples.len(),
            "cached hits should avoid parsing every tuple"
        );
        assert_eq!(
            uncached_batch_verify_calls_for_tests(),
            1,
            "uncached misses should be verified in one backend pass"
        );
    }
    #[test]
    fn ed25519_batch_raw_api_all_cached_skips_signature_parse_and_verifier_setup() {
        reset_verify_ok_cache_for_tests();
        let triples = ed25519_hash_message_batch_fixture();
        for (message, signature, public_key) in &triples {
            verify(message, signature, public_key).expect("seed verify-ok cache");
        }
        reset_batch_cache_counters_for_tests();
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let raw_public_keys = triples
            .iter()
            .map(|(_, _, public_key)| public_key.as_bytes().as_slice())
            .collect::<Vec<_>>();
        Ed25519Sha512::verify_batch_deterministic(&messages, &signatures, &raw_public_keys)
            .expect("raw all-cached batch verifies");
        assert_eq!(signature_parse_calls_for_tests(), 0);
        assert_eq!(uncached_batch_verify_calls_for_tests(), 0);
    }
    #[test]
    fn ed25519_batch_mixed_cached_and_uncached_reports_lowest_index() {
        reset_verify_ok_cache_for_tests();
        let mut triples = ed25519_hash_message_batch_fixture();
        for (message, signature, public_key) in [0usize, 2]
            .into_iter()
            .map(|idx| (&triples[idx].0, &triples[idx].1, &triples[idx].2))
        {
            verify(message, signature, public_key).expect("seed verify-ok cache");
        }
        triples[1].1[0] ^= 0x01;
        triples[3].1[0] ^= 0x01;
        reset_batch_cache_counters_for_tests();
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .map(|(_, _, public_key)| {
                crate::ed25519_parse_public_key(public_key.as_bytes()).expect("parse key")
            })
            .collect::<Vec<_>>();
        let mut scratch = crate::Ed25519BatchScratch::default();
        crate::ed25519_verify_batch_preparsed_deterministic_with_scratch(
            &messages,
            &signatures,
            &public_keys,
            &mut scratch,
        )
        .expect_err("mixed cached/uncached batch must reject tampered signatures");
        assert!(
            signature_parse_calls_for_tests() < triples.len(),
            "cached hits should not be parsed again"
        );
        let (idx, _detail) = crate::ed25519_first_bad_preparsed_deterministic_with_scratch(
            &messages,
            &signatures,
            &public_keys,
            &mut scratch,
        )
        .expect("tampered tuple must be found");
        assert_eq!(idx, 1);
    }
    #[test]
    fn ed25519_first_bad_preparsed_reports_lowest_original_index_with_cache_hits() {
        let mut triples = ed25519_batch_fixture();
        for (message, signature, public_key) in triples.iter().take(2) {
            verify(message, signature, public_key).expect("seed verify-ok cache");
        }
        triples[3].1[0] ^= 0x80;
        let messages = triples
            .iter()
            .map(|(message, _, _)| message.as_slice())
            .collect::<Vec<_>>();
        let signatures = triples
            .iter()
            .map(|(_, signature, _)| signature.as_slice())
            .collect::<Vec<_>>();
        let public_keys = triples
            .iter()
            .map(|(_, _, public_key)| {
                crate::ed25519_parse_public_key(public_key.as_bytes()).expect("parse key")
            })
            .collect::<Vec<_>>();
        let mut scratch = crate::Ed25519BatchScratch::default();
        let (idx, _detail) = crate::ed25519_first_bad_preparsed_deterministic_with_scratch(
            &messages,
            &signatures,
            &public_keys,
            &mut scratch,
        )
        .expect("tampered tuple must be found");
        assert_eq!(idx, 3);
    }
    #[test]
    fn verify_rejects_low_order_public_key_signatures() {
        fn hash_mod_order(
            r: &EdwardsPoint,
            pk_bytes: &[u8; 32],
            msg: &[u8],
            order: usize,
        ) -> usize {
            let mut h = Sha512::new();
            h.update(r.compress().as_bytes());
            h.update(pk_bytes);
            h.update(msg);
            let k = Scalar::from_hash(h);
            (k.to_bytes()[0] as usize) % order
        }
        fn find_forged_signature(pk: &ed25519_dalek::VerifyingKey) -> (Vec<u8>, [u8; 64]) {
            let a_point = pk.to_edwards();
            let mut order = 1usize;
            let mut acc = a_point;
            while !acc.is_identity() {
                acc += a_point;
                order += 1;
                assert!(order <= 8, "torsion order exceeded expected bound");
            }
            let mut torsion_points = Vec::with_capacity(order);
            let mut acc = EdwardsPoint::identity();
            for _ in 0..order {
                torsion_points.push(acc);
                acc += a_point;
            }
            for counter in 0u32..512 {
                let msg = format!("iroha-low-order-{counter}").into_bytes();
                for (m, r_point) in torsion_points.iter().enumerate() {
                    let k_mod = hash_mod_order(r_point, pk.as_bytes(), &msg, order);
                    let expected_m = (order - k_mod) % order;
                    if m == expected_m {
                        let mut sig = [0u8; 64];
                        sig[..32].copy_from_slice(r_point.compress().as_bytes());
                        return (msg, sig);
                    }
                }
            }
            panic!("failed to forge low-order signature");
        }
        let pk = ed25519_dalek::VerifyingKey::from_bytes(&ED25519_SMALL_ORDER_POINT)
            .expect("low-order public key should parse");
        let (message, sig_bytes) = find_forged_signature(&pk);
        let signature = Signature::from_bytes(&sig_bytes);
        pk.verify(&message, &signature)
            .expect("non-strict verify accepts low-order key signature");
        let err = verify(&message, &sig_bytes, &pk);
        assert!(matches!(err, Err(Error::BadSignature)));
    }
}
