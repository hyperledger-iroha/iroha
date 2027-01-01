//! This module contains structures and implementations related to the cryptographic parts of the Iroha.
mod algorithm;
#[cfg(doctest)]
mod bfv_api_boundary;
#[cfg(any(test, feature = "bfv-test-fixtures"))]
pub mod bfv_test_fixtures;
#[cfg(feature = "bls")]
mod bls_decode_cache;
#[cfg(test)]
mod captured_schema_tests;
mod codec_refusal;
mod confidential;
mod consensus_signatures;
pub use codec_refusal::LocalCodecRefusal;
pub use consensus_signatures::{ConsensusContext, consensus_pop_prove, consensus_pop_verify};
#[cfg(feature = "pqc")]
pub use consensus_signatures::{consensus_sign_mldsa, consensus_verify_mldsa};
#[cfg(feature = "pqc")]
pub mod confidential_memo;
/// Authenticated, process-local spooling for bounded confidential chunks.
pub mod confidential_spool;
mod decode_validation_cache;
#[cfg(feature = "bls")]
/// Verification primitives for drand BLS12-381 randomness beacons.
pub mod drand;
mod ed25519_decode_cache;
/// Symmetric/asymmetric encryption utilities.
pub mod encryption;
/// Baseline BFV fully homomorphic encryption primitives.
pub mod fhe_bfv;
mod hash;
#[cfg(feature = "pqc")]
/// Hybrid KEM/DEM helpers used by SoraFS payload envelopes.
pub mod hybrid;
/// Key exchange protocols.
pub mod kex;
mod mac;
pub use mac::{constant_time_eq, hmac_sha256};
mod merkle;
mod merkle_map;
#[cfg(feature = "pqc")]
mod mldsa_batch;
#[cfg(feature = "pqc")]
mod mldsa_seed;
pub use public_ip::is_public_ip;
pub use soranet_pq::MlDsaSuite;
/// CPU verification split by signer or, for one short message, by matrix rows.
#[cfg(all(feature = "pqc", feature = "rayon"))]
pub use soranet_pq::verify_mldsa_batch_split;
/// Cooperative ML-DSA-87 verification, prepared keys and typed ML-DSA-65 operations.
#[cfg(feature = "pqc")]
pub use soranet_pq::{
    MlDsa87Verifier, MlDsaPreparedVerifyingKey, sign_mldsa65_detached, verify_mldsa65_detached,
};
mod multihash;
/// Canonical native commitment framing and its frozen semantic profile.
pub mod native_commitment;
mod parallel;
/// Lane privacy commitment registry (NX-10).
pub mod privacy;
mod public_ip;
mod public_key_text;
/// RAM-LFE commitment and evaluation interfaces.
pub mod ram_lfe;
pub(crate) mod rng;
#[cfg(feature = "bls")]
/// Fixed-suite threshold-BLS public transcript and signature validation.
pub mod threshold_bls;
#[cfg(feature = "bls")]
/// Folded timed Open Vote Network ballots with intrinsic threshold release.
pub mod timed_ovn;
#[cfg(feature = "bls")]
/// Generic timelock-encryption KEM/DEM helpers outside the folded ballot path.
pub mod tle;
/// SHAKE256 expansion into caller-owned buffers.
pub mod xof;
/// Deterministic dual-`rand_core` RNG used by protocols that must replay an
/// exact prover-randomness schedule from secret seed material.
pub use rng::rng_from_seed_slice;
mod secrecy;
pub mod secret_file;
mod signature;
pub mod sorafs;
#[cfg(feature = "pqc")]
pub mod soranet;
#[cfg(feature = "pqc")]
pub mod streaming;
#[cfg(test)]
mod test_allocations;
/// Canonical exact numeric facade for lower-level authenticated protocol crates.
///
/// These are direct re-exports, so their type identity and Norito encoding are
/// exactly those of `iroha_primitives`; the facade lets protocol crates already
/// anchored on `iroha_crypto` avoid an otherwise unnecessary dependency edge.
pub mod numeric {
    pub use iroha_primitives::numeric::{
        Numeric, NumericOperationError, Quantity, RoundingMode, XOR_QUANTITY_SCALE, XorQuantity,
        XorQuantityError,
    };
}
#[cfg(test)]
mod numeric_facade_tests {
    #[test]
    fn quantity_facade_preserves_type_identity_and_wire_roundtrip() {
        let direct: iroha_primitives::numeric::Quantity =
            "1.25".parse().expect("canonical quantity");
        let facade: super::numeric::Quantity = direct;
        let bytes = norito::to_bytes(&facade).expect("encode facade quantity");
        let decoded = norito::decode_from_bytes::<iroha_primitives::numeric::Quantity>(&bytes)
            .expect("decode direct quantity");
        assert_eq!(decoded, facade);
    }
}
#[cfg(feature = "sm")]
pub mod sm;
mod varint;
#[cfg(feature = "bls")]
/// Verifiable Random Function (VRF) based on BLS12-381 signatures.
///
/// This module exposes a simple VRF interface where the proof is a BLS
/// signature over a pre-hashed input with an Iroha-specific domain tag and the
/// output is a 32-byte Blake2b hash of the signature bytes with a distinct
/// domain tag. The construction avoids cross-protocol collisions with regular
/// signatures and keeps verification simple and efficient.
///
/// Determinism and cross-arch stability:
/// - The message prehash uses raw Blake2b-256 over
///   `b"iroha:vrf:v1:input|" || network_id[32] || "|" || input`.
/// - Proofs are BLS signatures produced by the canonical BLS implementation in
///   this crate; verification accepts the same bytes.
/// - Outputs are computed as raw Blake2b-256 over
///   `b"iroha:vrf:v1:output" || proof_bytes`.
pub mod vrf;
#[cfg(feature = "bls")]
/// BLS12-381 signing suites that have their own namespace.
///
/// [`consensus`](bls::consensus) is the only API that signs under the IETF min-pk
/// proof-of-possession ciphersuite `DST_SIG`: Sumeragi votes, proposals, timeouts, echoes
/// and RS16 availability statements (`specs/sumeragi.md` §1 item 6). Every other BLS
/// signature of this crate keeps the w3f transcript; the verify-only Ethereum
/// sync-committee API shares only the tag's hash-to-curve.
pub mod bls {
    pub use crate::signature::bls::consensus;
    // Crate-internal `bls::…` paths keep resolving to the shared BLS owner.
    pub(crate) use crate::signature::bls::*;
}
#[cfg(feature = "bls")]
pub use self::signature::bls::{
    BlsNormal, BlsNormalPrivateKey, BlsNormalPublicKey, BlsSmall, BlsSmallPrivateKey,
    BlsSmallPublicKey, ETHEREUM_BLS_POP_DST, ethereum_bls_pop_fast_aggregate_verify,
    ethereum_bls_pop_validate_public_keys, ethereum_bls_pop_verify_committee,
};
#[cfg(all(feature = "bls", feature = "pqc"))]
/// ML-DSA-65 consensus signatures of the hybrid post-quantum Sumeragi suite
/// (`specs/sumeragi_pq_finality.md` §4.2): deterministic FIPS 204 signing over the same
/// allowlisted preimages as [`bls::consensus`], under the context `"sumeragi/consensus"`.
pub use self::signature::mldsa_consensus;
#[cfg(feature = "pqc")]
/// ML-DSA-65 signatures of private-settlement committee members: deterministic FIPS 204
/// signing over settlement purpose domains, under the context `"iroha/private-settlement"`.
pub use self::signature::mldsa_settlement;
pub use blake2;
mod prepared_decode;
pub use prepared_decode::{
    PreparedCryptoDecodeError, PreparedPublicKeyDecode, PreparedSignatureDecode,
    PublicKeyDecodeAdmissionError, PublicKeyJsonAdmissionError, RetainedPublicKeyDecodeError,
};
mod public_key_allocation;
mod public_key_decode;
mod public_key_input;
use core::{fmt, str::FromStr};
pub use public_key_allocation::{ChargedPublicKey, PublicKeyAllocationError};
pub use public_key_input::PublicKeyEnvelopeError;
pub use signature::admission::{
    SignatureVerificationError, verify_ed25519_signature_borrowed,
    verify_ed25519_signatures_borrowed, verify_signature_borrowed,
};
#[cfg(feature = "bls")]
pub use signature::admission::{
    verify_bls_normal_pop_borrowed, verify_bls_normal_signature_borrowed,
};
#[cfg(feature = "bls")]
pub use signature::bls::aggregate_custody::{AggregateScratchError, BlsNormalAggregateScratch};
#[cfg(any(feature = "bls", feature = "pqc"))]
use std::sync::Arc;
#[cfg(feature = "bls")]
use std::sync::{Mutex, OnceLock};
use std::{
    borrow::{Cow, ToOwned as _},
    boxed::Box,
    format,
    string::{String, ToString as _},
    vec,
    vec::Vec,
};
/// Convenience alias for the historical Blake2b-256 digest type which was
/// previously exported directly from the `blake2` crate. The upstream crate
/// removed this alias in 0.10, so we offer it here to keep the existing API
/// surface for downstream users.
pub type Blake2b256 = blake2::Blake2b<blake2::digest::consts::U32>;
pub use confidential::{
    ConfidentialKeyError, ConfidentialKeyset, derive_keyset, derive_keyset_from_slice,
    generate_keyset,
};
pub use error::Error;
use error::ParseError;
pub use fhe_bfv::*;
pub use hash::*;
#[cfg(feature = "pqc")]
pub use hybrid::{
    DerivedSecret as HybridDerivedSecret, HybridError, HybridKemCiphertext, HybridKeyPair,
    HybridPublicKey, HybridSecretKey, HybridSuite, decapsulate as hybrid_decapsulate,
    encapsulate as hybrid_encapsulate, encapsulate_from_opening as hybrid_encapsulate_from_opening,
};
use iroha_primitives::const_vec::ConstVec;
use iroha_schema::{Declaration, IntoSchema, MetaMap, Metadata, NamedFieldsMeta, TypeId};
pub use merkle::{
    ChargedMerkleTree, CompactMerkleProof, MerkleError, MerkleProof, MerkleTree,
    MerkleTreeCommitment,
};
pub use merkle_map::{
    MAX_NORITO_DOMAIN_BYTES, MAX_NORITO_KEY_BYTES, MAX_NORITO_RANGE_PROOF_BYTES,
    MAX_NORITO_RANGE_ROWS, MAX_NORITO_TREE_ENTRIES, MAX_NORITO_TREE_PAYLOAD_BYTES,
    MAX_NORITO_VALUE_BYTES, MerkleMap, MerkleMapEdit, MerkleMapError, MerkleMapLookupProof,
    MerkleMapNode, MerkleMapNodeRef, MerkleMapNodeStore, MerkleMapProof, MerkleMapProofStep,
    MerkleMapRangeError, MerkleMapRangeProof, MerkleMapReadError, MerkleMapRoot,
    MerkleMapStoreNode, MerkleMapUpdateError, MerkleMapUpdateWorkspace, MerkleMapValueRef,
    NoritoKeyDigestRangeProofV1, NoritoKeyDigestRangeTreeV1, NoritoKeyRangeError,
    NoritoKeyRangeExternalProofV1, NoritoKeyRangeExternalV1, NoritoKeyRangeNodeStoreV1,
    NoritoKeyRangeProofV1, NoritoKeyRangeTreeV1, NoritoKeyRangeVerifyRequestV1,
    VerifiedNoritoKeyDigestRangeV1, VerifiedNoritoKeyRangeExternalV1, VerifiedNoritoKeyRangeV1,
    digest_norito_value_frame_v1,
};
pub use privacy::{
    CommitmentScheme, LaneCommitmentId, LanePrivacyCommitment, MerkleCommitment, MerkleWitness,
    PrivacyError, PrivacyWitness, lane_merkle_leaf_hash, lane_merkle_node_hash,
};
pub use public_key_text::{PublicKeyText, public_key_text_parts};
pub use ram_lfe::*;
#[cfg(feature = "sm")]
pub use sm::{Sm2PrivateKey, Sm2PublicKey, Sm2Signature, Sm3Digest, Sm4Key};
#[cfg(feature = "bls")]
use w3f_bls::SerializableToBytes;
// Zeroize trait is only required under configurations that use it.
use self::signature::mldsa::Parameters as MlDsaParameters;
pub use self::signature::secp256k1::EcdsaSecp256k1Sha256;
pub use self::signature::*;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};
#[cfg(feature = "gost")]
pub mod gost {
    //! Public wrapper exposing the GOST signature helpers.
    pub use super::signature::gost::*;
}
use crate::secrecy::Secret;
pub use algorithm::{Algorithm, BLS_NORMAL, BLS_SMALL, ED_25519, SECP_256_K1};
mod implementation;
pub use implementation::{CryptoOperation, UnsupportedImplementation};

/// Securely wipe a supported value before confidential discard.
///
/// This bridge lets dependent crates erase scalars and containers using
/// [`zeroize::Zeroize`]'s volatile writes and compiler fences without taking a
/// separate dependency on `zeroize`. The value may intentionally become
/// invalid and must not be used after this call.
pub fn zeroize_value_for_confidential_discard<T: Zeroize + ?Sized>(value: &mut T) {
    <T as Zeroize>::zeroize(value);
}

/// Domain separator for BLS Proof-of-Possession over a validator public key.
/// Message = Hash("iroha:bls:pop:v1" || `pk_bytes`)
#[cfg(feature = "bls")]
const POP_DST: &str = "iroha:bls:pop:v1";
fn is_all_zero_material(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.iter().all(|&byte| byte == 0)
}
#[cfg(all(test, feature = "pqc"))]
std::thread_local! {
    static PUBLIC_KEY_VALIDATION_CALLS: core::cell::Cell<usize> =
        const { core::cell::Cell::new(0) };
}
#[cfg(all(test, feature = "pqc"))]
fn record_public_key_validation_call() {
    PUBLIC_KEY_VALIDATION_CALLS.with(|calls| calls.set(calls.get() + 1));
}
#[cfg(all(test, feature = "pqc"))]
fn reset_public_key_validation_call_count() {
    PUBLIC_KEY_VALIDATION_CALLS.with(|calls| calls.set(0));
}
#[cfg(all(test, feature = "pqc"))]
fn public_key_validation_call_count() -> usize {
    PUBLIC_KEY_VALIDATION_CALLS.with(core::cell::Cell::get)
}
// FIPS 204 wire widths are stable protocol constants. Keep them available
// when the optional native PQC backend is disabled so
// parsers preserve the same framing and algorithm discriminant.
/// Encoded FIPS 204 ML-DSA-65 public key length.
pub const ML_DSA_65_PUBLIC_KEY_BYTES: usize = 1_952;
/// Encoded FIPS 204 ML-DSA-65 signature length.
pub const ML_DSA_65_SIGNATURE_BYTES: usize = 3_309;
/// Encoded FIPS 204 ML-DSA-65 expanded secret key length.
pub const ML_DSA_65_SECRET_KEY_BYTES: usize = 4_032;
/// Length of an encoded FIPS 204 ML-DSA-87 public key.
pub const ML_DSA_87_PUBLIC_KEY_BYTES: usize = 2_592;
/// Length of a detached FIPS 204 ML-DSA-87 signature.
pub const ML_DSA_87_SIGNATURE_BYTES: usize = 4_627;
/// Length of an expanded FIPS 204 ML-DSA-87 private key.
pub const ML_DSA_87_SECRET_KEY_BYTES: usize = 4_896;
/// Encoded Aigis-Sig2-SM3 public key length.
pub const AIGIS_SIG2_PUBLIC_KEY_BYTES: usize = iroha_aigis::PUBLIC_KEY_BYTES;
/// Detached Aigis-Sig2-SM3 signature length.
pub const AIGIS_SIG2_SIGNATURE_BYTES: usize = iroha_aigis::SIGNATURE_BYTES;
/// Upper bound for a text key file, including its multihash header and line ending.
/// Both ML-DSA-65 and ML-DSA-87 expanded private keys fit when hex encoded.
pub const MAX_PRIVATE_KEY_FILE_BYTES: usize = 10 * 1024;
/// Protocol-wide ceiling for the raw payload of any canonical public key.
///
/// This excludes the one-byte algorithm tag stored by [`PublicKey`]. The
/// largest accepted payload is an SM2 envelope: a two-byte identifier-length
/// field, at most `u16::MAX / 8` identifier bytes because SM2 carries that
/// length in bits, and a 65-byte uncompressed SEC1 point. The ceiling remains
/// feature-independent so admission and transport geometry cannot vary with
/// compiled algorithms.
pub const MAX_PUBLIC_KEY_PAYLOAD_BYTES: usize = 2 + (u16::MAX as usize / 8) + 65;

/// Check that `payload` has the structural envelope of an `algorithm` public key,
/// without decoding it.
///
/// This is the check that account-ID witnesses pass before any key is decoded
/// (`specs/account_id_commitment.md` section 5.3, step W3): the exact length
/// of every fixed-length algorithm and its non-zero material, the secp256k1
/// compression prefix, the Aigis-Sig2-SM3 envelope, and for SM2 the
/// identifier length prefix, the UTF-8 identifier, the total length and the
/// SEC1 tag. It needs no cryptographic implementation, so its verdict is the
/// same in every build. A payload that passes may still fail to decode; only
/// [`PublicKey::from_bytes`] establishes cryptographic validity.
///
/// # Errors
///
/// [`ParseError::Invalid`] naming the envelope rule that `payload` breaks.
pub fn validate_public_key_structure(
    algorithm: Algorithm,
    payload: &[u8],
) -> Result<(), ParseError> {
    validate_public_key_structural_envelope(algorithm, payload)
}

/// Validate only the structural wire envelope of a compact public key.
/// Successful checks allocate no backing; ordinary failure diagnostics own text.
///
/// Cryptographic validity is established at every public constructor and
/// decoder. Serializers nevertheless reject structurally forged in-crate
/// values without reparsing keys or consulting algorithm caches.
fn validate_public_key_structural_envelope(
    algorithm: Algorithm,
    payload: &[u8],
) -> Result<(), ParseError> {
    public_key_structural_envelope_reason(algorithm, payload)
        .map_err(|message| ParseError::Invalid(message.to_owned()))
}

// Original structural predicates shared with the allocation-free bounded encoder.
fn public_key_structural_envelope_reason(
    algorithm: Algorithm,
    payload: &[u8],
) -> Result<(), &'static str> {
    let exact_len = |expected: usize| {
        (payload.len() == expected && !is_all_zero_material(payload))
            .then_some(())
            .ok_or("invalid public key structural envelope")
    };
    match algorithm {
        Algorithm::Ed25519 => exact_len(32),
        Algorithm::Secp256k1 => {
            exact_len(33)?;
            matches!(payload.first().copied(), Some(0x02 | 0x03))
                .then_some(())
                .ok_or("invalid secp256k1 public key envelope")
        }
        Algorithm::MlDsa => exact_len(ML_DSA_65_PUBLIC_KEY_BYTES),
        Algorithm::MlDsa87 => exact_len(ML_DSA_87_PUBLIC_KEY_BYTES),
        Algorithm::AigisSig2Sm3 => iroha_aigis::valid_public_key(payload)
            .then_some(())
            .ok_or("invalid Aigis-Sig2-SM3 public key"),
        Algorithm::BlsNormal => exact_len(48),
        Algorithm::BlsSmall => exact_len(96),
        Algorithm::Gost3410_2012_256ParamSetA
        | Algorithm::Gost3410_2012_256ParamSetB
        | Algorithm::Gost3410_2012_256ParamSetC => exact_len(64),
        Algorithm::Gost3410_2012_512ParamSetA | Algorithm::Gost3410_2012_512ParamSetB => {
            exact_len(128)
        }
        Algorithm::Sm2 => {
            const PREFIX_BYTES: usize = 2;
            const SEC1_BYTES: usize = 65;
            let prefix: [u8; PREFIX_BYTES] = payload
                .get(..PREFIX_BYTES)
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or("invalid SM2 public key envelope")?;
            let distid_len = usize::from(u16::from_be_bytes(prefix));
            if distid_len > usize::from(u16::MAX) / 8 {
                return Err("invalid SM2 public key envelope");
            }
            let sec1_start = PREFIX_BYTES
                .checked_add(distid_len)
                .ok_or("invalid SM2 public key envelope")?;
            let expected = sec1_start
                .checked_add(SEC1_BYTES)
                .ok_or("invalid SM2 public key envelope")?;
            if payload.len() != expected
                || core::str::from_utf8(&payload[PREFIX_BYTES..sec1_start]).is_err()
                || payload.get(sec1_start) != Some(&0x04)
            {
                return Err("invalid SM2 public key envelope");
            }
            Ok(())
        }
    }
}

/// Key pair generation option. Passed to a specific algorithm.
pub enum KeyGenOption<K> {
    /// Use random number generator
    #[cfg(feature = "rand")]
    Random,
    /// Deterministically derive from secret seed material.
    ///
    /// This option does not estimate or add entropy. Production callers must
    /// supply a secret seed with at least 256 bits of entropy; public values,
    /// labels, and passwords are unsafe inputs.
    UseSeed(Vec<u8>),
    /// Derive from a private key
    FromPrivateKey(K),
}
impl<K> fmt::Debug for KeyGenOption<K> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(feature = "rand")]
            Self::Random => formatter.write_str("Random"),
            Self::UseSeed(seed) => formatter
                .debug_struct("UseSeed")
                .field("len", &seed.len())
                .finish(),
            Self::FromPrivateKey(_) => formatter.write_str("FromPrivateKey([REDACTED])"),
        }
    }
}
/// Pair of Public and Private keys.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeyPair {
    /// Public key.
    public_key: PublicKey,
    /// Private key.
    private_key: PrivateKey,
}
#[cfg(feature = "rand")]
impl KeyPair {
    /// Fallibly generate a random key pair using a default [`Algorithm`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::KeyGen`] when the selected algorithm cannot generate an
    /// internally consistent key pair.
    pub fn try_random() -> Result<Self, Error> {
        Self::try_random_with_algorithm(Algorithm::default())
    }
    /// Generate a random key pair using a default [`Algorithm`].
    pub fn random() -> Self {
        Self::try_random().expect("random key generation should succeed for the default algorithm")
    }
    /// Fallibly generate a random key pair.
    ///
    /// # Errors
    ///
    /// Returns [`Error::KeyGen`] when the selected algorithm cannot generate an
    /// internally consistent key pair. Returns [`Error::UnsupportedImplementation`]
    /// when the canonical algorithm has no compiled key-generation implementation.
    pub fn try_random_with_algorithm(algorithm: Algorithm) -> Result<Self, Error> {
        match algorithm {
            Algorithm::Ed25519 => {
                ed25519::Ed25519Sha512::random_keypair().map(Self::from_ed25519_keys)
            }
            Algorithm::Secp256k1 => {
                secp256k1::EcdsaSecp256k1Sha256::try_keypair(KeyGenOption::Random).map(Into::into)
            }
            #[cfg(feature = "pqc")]
            Algorithm::AigisSig2Sm3 => signature::aigis::random_keypair(),
            #[cfg(feature = "pqc")]
            Algorithm::MlDsa | Algorithm::MlDsa87 => mldsa_seed::derivation::random_keypair(
                MlDsaParameters::for_algorithm(algorithm).expect("matched an ML-DSA algorithm"),
            ),
            #[cfg(feature = "gost")]
            Algorithm::Gost3410_2012_256ParamSetA
            | Algorithm::Gost3410_2012_256ParamSetB
            | Algorithm::Gost3410_2012_256ParamSetC
            | Algorithm::Gost3410_2012_512ParamSetA
            | Algorithm::Gost3410_2012_512ParamSetB => {
                let (public, secret) = signature::gost::generate_random_keypair(algorithm)?;
                let public_key = PublicKey(PublicKeyCompact::new(algorithm, public.as_bytes()));
                let private_key = PrivateKey(Box::new(Secret::new(PrivateKeyInner::Gost {
                    algorithm,
                    secret,
                })));
                KeyPair::new(public_key, private_key)
            }
            #[cfg(feature = "bls")]
            Algorithm::BlsNormal => bls::BlsNormal::try_keypair(KeyGenOption::Random)
                .map(Into::into)
                .map_err(|err| Error::KeyGen(err.to_string())),
            #[cfg(feature = "bls")]
            Algorithm::BlsSmall => bls::BlsSmall::try_keypair(KeyGenOption::Random)
                .map(Into::into)
                .map_err(|err| Error::KeyGen(err.to_string())),
            #[cfg(feature = "sm")]
            Algorithm::Sm2 => {
                let mut rng = rand::rngs::SysRng;
                let private =
                    sm::Sm2PrivateKey::try_random(sm::Sm2PublicKey::default_distid(), &mut rng)
                        .map_err(|err| Error::KeyGen(err.to_string()))?;
                let private_key = PrivateKey(Box::new(Secret::new(PrivateKeyInner::Sm2(private))));
                Self::from_private_key(private_key)
            }
            #[cfg(not(feature = "pqc"))]
            Algorithm::MlDsa | Algorithm::MlDsa87 | Algorithm::AigisSig2Sm3 => Err(
                Error::UnsupportedImplementation(UnsupportedImplementation {
                    algorithm,
                    operation: CryptoOperation::GenerateKeyPair,
                }),
            ),
            #[cfg(not(feature = "bls"))]
            Algorithm::BlsNormal | Algorithm::BlsSmall => Err(Error::UnsupportedImplementation(
                UnsupportedImplementation {
                    algorithm,
                    operation: CryptoOperation::GenerateKeyPair,
                },
            )),
            #[cfg(not(feature = "gost"))]
            Algorithm::Gost3410_2012_256ParamSetA
            | Algorithm::Gost3410_2012_256ParamSetB
            | Algorithm::Gost3410_2012_256ParamSetC
            | Algorithm::Gost3410_2012_512ParamSetA
            | Algorithm::Gost3410_2012_512ParamSetB => Err(Error::UnsupportedImplementation(
                UnsupportedImplementation {
                    algorithm,
                    operation: CryptoOperation::GenerateKeyPair,
                },
            )),
            #[cfg(not(feature = "sm"))]
            Algorithm::Sm2 => Err(Error::UnsupportedImplementation(
                UnsupportedImplementation {
                    algorithm,
                    operation: CryptoOperation::GenerateKeyPair,
                },
            )),
        }
    }
    /// Generate a random key pair
    pub fn random_with_algorithm(algorithm: Algorithm) -> Self {
        Self::try_random_with_algorithm(algorithm)
            .expect("random key generation should succeed for supported algorithms")
    }
}
impl KeyPair {
    /// Public key.
    #[inline]
    pub fn public_key(&self) -> &PublicKey {
        &self.public_key
    }
    /// Private key.
    #[inline]
    pub fn private_key(&self) -> &PrivateKey {
        &self.private_key
    }
    /// Fallibly derive a key pair from seed material.
    ///
    /// Ed25519 uses the seed directly when 32 bytes are provided; other lengths are
    /// hashed with SHA-256 to obtain a canonical 32-byte seed.
    /// ML-DSA-65 and ML-DSA-87 use suite-specific HKDF-SHA-512 labels to
    /// derive their 32-byte FIPS 204 key-generation seeds.
    ///
    /// Deterministic derivation does not add entropy. Production callers must
    /// supply secret seed material with at least 256 bits of entropy. Prefer
    /// [`KeyPair::try_random_with_algorithm`] when reproducibility is not
    /// required.
    ///
    /// # Errors
    ///
    /// Returns [`Error::KeyGen`] when the selected algorithm cannot derive an
    /// internally consistent key pair from the seed material. Returns
    /// [`Error::UnsupportedImplementation`] when its key-generation implementation
    /// is unavailable, after zeroizing the moved seed.
    #[inline]
    pub fn try_from_seed(seed: Vec<u8>, algorithm: Algorithm) -> Result<Self, Error> {
        if algorithm == Algorithm::Ed25519 {
            return Self::from_ed25519_seed(seed);
        }
        Self::from_selected_seed(seed, algorithm)
    }

    fn from_ed25519_seed(seed: Vec<u8>) -> Result<Self, Error> {
        ed25519::Ed25519Sha512::keypair_from_seed(seed).map(Self::from_ed25519_keys)
    }

    // Keep the full dispatcher in the library. A caller selecting Ed25519 can
    // link its single derivation without copying other backends into the caller.
    #[inline(never)]
    fn from_selected_seed(seed: Vec<u8>, algorithm: Algorithm) -> Result<Self, Error> {
        match algorithm {
            Algorithm::Ed25519 => Self::from_ed25519_seed(seed),
            Algorithm::Secp256k1 => {
                secp256k1::EcdsaSecp256k1Sha256::try_keypair(KeyGenOption::UseSeed(seed))
                    .map(Into::into)
            }
            #[cfg(feature = "pqc")]
            Algorithm::AigisSig2Sm3 => signature::aigis::keypair_from_seed(Zeroizing::new(seed)),
            #[cfg(feature = "pqc")]
            Algorithm::MlDsa | Algorithm::MlDsa87 => {
                let parameters =
                    MlDsaParameters::for_algorithm(algorithm).expect("matched an ML-DSA algorithm");
                let seed = Zeroizing::new(seed);
                mldsa_seed::derivation::keypair_from_seed(parameters, seed.as_slice())
            }
            #[cfg(feature = "gost")]
            Algorithm::Gost3410_2012_256ParamSetA
            | Algorithm::Gost3410_2012_256ParamSetB
            | Algorithm::Gost3410_2012_256ParamSetC
            | Algorithm::Gost3410_2012_512ParamSetA
            | Algorithm::Gost3410_2012_512ParamSetB => {
                let seed = Zeroizing::new(seed);
                let (public, secret) =
                    signature::gost::generate_seeded_keypair(algorithm, seed.as_slice())?;
                let public_key = PublicKey(PublicKeyCompact::new(algorithm, public.as_bytes()));
                let private_key = PrivateKey(Box::new(Secret::new(PrivateKeyInner::Gost {
                    algorithm,
                    secret,
                })));
                KeyPair::new(public_key, private_key)
            }
            #[cfg(feature = "bls")]
            Algorithm::BlsNormal => bls::BlsNormal::try_keypair(KeyGenOption::UseSeed(seed))
                .map(Into::into)
                .map_err(|err| Error::KeyGen(err.to_string())),
            #[cfg(feature = "bls")]
            Algorithm::BlsSmall => bls::BlsSmall::try_keypair(KeyGenOption::UseSeed(seed))
                .map(Into::into)
                .map_err(|err| Error::KeyGen(err.to_string())),
            #[cfg(feature = "sm")]
            Algorithm::Sm2 => {
                let seed = Zeroizing::new(seed);
                let private =
                    sm::Sm2PrivateKey::from_seed(Sm2PublicKey::default_distid(), seed.as_slice())
                        .map_err(|err| Error::KeyGen(err.to_string()))?;
                let private_key = PrivateKey(Box::new(Secret::new(PrivateKeyInner::Sm2(private))));
                Self::from_private_key(private_key)
            }
            #[cfg(not(feature = "pqc"))]
            Algorithm::MlDsa | Algorithm::MlDsa87 | Algorithm::AigisSig2Sm3 => {
                let _secret_seed = Zeroizing::new(seed);
                Err(Error::UnsupportedImplementation(
                    UnsupportedImplementation {
                        algorithm,
                        operation: CryptoOperation::GenerateKeyPair,
                    },
                ))
            }
            #[cfg(not(feature = "bls"))]
            Algorithm::BlsNormal | Algorithm::BlsSmall => {
                let _secret_seed = Zeroizing::new(seed);
                Err(Error::UnsupportedImplementation(
                    UnsupportedImplementation {
                        algorithm,
                        operation: CryptoOperation::GenerateKeyPair,
                    },
                ))
            }
            #[cfg(not(feature = "gost"))]
            Algorithm::Gost3410_2012_256ParamSetA
            | Algorithm::Gost3410_2012_256ParamSetB
            | Algorithm::Gost3410_2012_256ParamSetC
            | Algorithm::Gost3410_2012_512ParamSetA
            | Algorithm::Gost3410_2012_512ParamSetB => {
                let _secret_seed = Zeroizing::new(seed);
                Err(Error::UnsupportedImplementation(
                    UnsupportedImplementation {
                        algorithm,
                        operation: CryptoOperation::GenerateKeyPair,
                    },
                ))
            }
            #[cfg(not(feature = "sm"))]
            Algorithm::Sm2 => {
                let _secret_seed = Zeroizing::new(seed);
                Err(Error::UnsupportedImplementation(
                    UnsupportedImplementation {
                        algorithm,
                        operation: CryptoOperation::GenerateKeyPair,
                    },
                ))
            }
        }
    }
    /// Derive a key pair from seed material.
    ///
    /// Ed25519 uses the seed directly when 32 bytes are provided; other lengths are
    /// hashed with SHA-256 to obtain a canonical 32-byte seed.
    /// ML-DSA-65 and ML-DSA-87 use suite-specific HKDF-SHA-512 labels to
    /// derive their 32-byte FIPS 204 key-generation seeds.
    ///
    /// Deterministic derivation does not add entropy. Production callers must
    /// supply secret seed material with at least 256 bits of entropy.
    #[inline]
    pub fn from_seed(seed: Vec<u8>, algorithm: Algorithm) -> Self {
        Self::try_from_seed(seed, algorithm)
            .expect("seeded key generation should succeed for supported algorithms")
    }
    /// Algorithm
    pub fn algorithm(&self) -> Algorithm {
        self.private_key.algorithm()
    }
    /// Construct a [`KeyPair`].
    ///
    /// See [`Self::into_parts`] for an opposite conversion.
    ///
    /// # Errors
    /// Returns [`Error::Parse`] if the public key payload is malformed, or
    /// [`Error::KeyGen`] if public and private keys don't make a pair.
    pub fn new(public_key: PublicKey, private_key: PrivateKey) -> Result<Self, Error> {
        #[cfg(feature = "pqc")]
        use crate::secrecy::ExposeSecret as _;
        let algorithm = private_key.algorithm();
        let (public_algorithm, public_payload) = public_key.try_to_bytes()?;
        let public_full = parse_public_key_material(public_algorithm, public_payload)?;
        #[cfg(not(feature = "gost"))]
        let _ = &public_full;
        if algorithm != public_algorithm {
            return Err(Error::KeyGen("Mismatch of key algorithms".to_owned()));
        }
        #[cfg(feature = "gost")]
        if matches!(
            algorithm,
            Algorithm::Gost3410_2012_256ParamSetA
                | Algorithm::Gost3410_2012_256ParamSetB
                | Algorithm::Gost3410_2012_256ParamSetC
                | Algorithm::Gost3410_2012_512ParamSetA
                | Algorithm::Gost3410_2012_512ParamSetB
        ) {
            use crate::secrecy::ExposeSecret;
            let gost_public = match &public_full {
                PublicKeyMaterial::Gost { bytes, .. } => *bytes,
                _ => {
                    return Err(Error::Parse(ParseError::Invalid(
                        "public key algorithm mismatch".to_owned(),
                    )));
                }
            };
            let gost_private = match private_key.0.expose_secret() {
                PrivateKeyInner::Gost { secret, .. } => secret,
                _ => unreachable!("algorithm indicates GOST"),
            };
            signature::gost::validate_key_pair(algorithm, gost_public, gost_private)
                .map_err(|err| Error::KeyGen(err.to_string()))?;
        }
        #[cfg(feature = "pqc")]
        if let PrivateKeyInner::MlDsa(secret_bytes) = private_key.0.expose_secret() {
            let derived_public = secret_bytes
                .public_key()
                .map_err(|err| Error::KeyGen(err.to_string()))?;
            let (_, derived_payload) = derived_public.try_to_bytes()?;
            if derived_payload != public_payload {
                return Err(Error::KeyGen(String::from("Key pair mismatch")));
            }
            return Ok(Self {
                public_key,
                private_key,
            });
        }
        if PublicKey::from(private_key.clone()) != public_key {
            return Err(Error::KeyGen(String::from("Key pair mismatch")));
        }
        Ok(Self {
            public_key,
            private_key,
        })
    }
    /// Get [`PublicKey`] and [`PrivateKey`] contained in the [`KeyPair`].
    pub fn into_parts(self) -> (PublicKey, PrivateKey) {
        (self.public_key, self.private_key)
    }
    /// Construct a [`KeyPair`] from a [`PrivateKey`] by deriving the matching [`PublicKey`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::KeyGen`] if the derived public key does not correspond to the provided
    /// private key material.
    pub fn from_private_key(private_key: PrivateKey) -> Result<Self, Error> {
        #[cfg(feature = "gost")]
        if matches!(
            private_key.algorithm(),
            Algorithm::Gost3410_2012_256ParamSetA
                | Algorithm::Gost3410_2012_256ParamSetB
                | Algorithm::Gost3410_2012_256ParamSetC
                | Algorithm::Gost3410_2012_512ParamSetA
                | Algorithm::Gost3410_2012_512ParamSetB
        ) {
            use crate::secrecy::ExposeSecret;
            let algorithm = private_key.algorithm();
            let gost_private = match private_key.0.expose_secret() {
                PrivateKeyInner::Gost { secret, .. } => secret,
                _ => unreachable!("algorithm indicates GOST"),
            };
            let derived = signature::gost::derive_public_key(algorithm, gost_private)
                .map_err(|err| Error::KeyGen(err.to_string()))?;
            let public_key = PublicKey(PublicKeyCompact::new(algorithm, derived.as_bytes()));
            return KeyPair::new(public_key, private_key);
        }
        let public_key = PublicKey::from_private_key(&private_key)?;
        #[cfg(feature = "pqc")]
        if private_key.algorithm() == Algorithm::AigisSig2Sm3 {
            return Ok(Self {
                public_key,
                private_key,
            });
        }
        #[cfg(feature = "sm")]
        if private_key.algorithm() == Algorithm::Sm2 {
            // SM2 derivation already produces the canonical point for this scalar and DistID.
            return Ok(Self {
                public_key,
                private_key,
            });
        }
        Self::new(public_key, private_key)
    }
}
/// Derives full [`KeyPair`] from its [`PrivateKey`] only.
impl From<PrivateKey> for KeyPair {
    fn from(value: PrivateKey) -> Self {
        KeyPair::from_private_key(value).expect(
            "deriving a key pair from a private key should succeed for supported algorithms",
        )
    }
}
impl From<(ed25519_dalek::VerifyingKey, ed25519_dalek::SigningKey)> for KeyPair {
    fn from(
        (public_key, private_key): (ed25519_dalek::VerifyingKey, ed25519_dalek::SigningKey),
    ) -> Self {
        Self::from_ed25519_keys((public_key, private_key.into()))
    }
}
impl KeyPair {
    fn from_ed25519_keys(
        (public_key, private_key): (ed25519::PublicKey, ed25519::PrivateKey),
    ) -> Self {
        Self {
            public_key: PublicKey(PublicKeyCompact::new(
                Algorithm::Ed25519,
                public_key.as_bytes(),
            )),
            private_key: PrivateKey(Box::new(Secret::new(PrivateKeyInner::Ed25519(private_key)))),
        }
    }
}
impl From<(secp256k1::PublicKey, secp256k1::PrivateKey)> for KeyPair {
    fn from((public_key, private_key): (secp256k1::PublicKey, secp256k1::PrivateKey)) -> Self {
        Self {
            public_key: PublicKey::new(PublicKeyFull::Secp256k1(public_key)),
            private_key: PrivateKey(Box::new(Secret::new(PrivateKeyInner::Secp256k1(
                private_key,
            )))),
        }
    }
}
#[cfg(feature = "bls")]
impl From<(bls::BlsNormalPublicKey, bls::BlsNormalPrivateKey)> for KeyPair {
    fn from(
        (public_key, private_key): (bls::BlsNormalPublicKey, bls::BlsNormalPrivateKey),
    ) -> Self {
        Self {
            public_key: PublicKey::new(PublicKeyFull::from_bls_normal_key(public_key)),
            private_key: PrivateKey(Box::new(Secret::new(PrivateKeyInner::BlsNormal(
                private_key,
            )))),
        }
    }
}
#[cfg(feature = "bls")]
impl From<(bls::BlsSmallPublicKey, bls::BlsSmallPrivateKey)> for KeyPair {
    fn from((public_key, private_key): (bls::BlsSmallPublicKey, bls::BlsSmallPrivateKey)) -> Self {
        Self {
            public_key: PublicKey::new(PublicKeyFull::from_bls_small_key(&public_key)),
            private_key: PrivateKey(Box::new(Secret::new(PrivateKeyInner::BlsSmall(
                private_key,
            )))),
        }
    }
}

/// Validated ML-DSA/SM2 material borrows its original canonical envelope.
/// Only owned decoded material enters the decoded-key cache.
#[cfg_attr(
    all(feature = "bls", not(feature = "sm")),
    expect(
        clippy::large_enum_variant,
        reason = "decoded BLS material stays inline so canonical key admission does not introduce an additional heap allocation"
    )
)]
enum PublicKeyMaterial<'a> {
    MlDsa(MlDsaParameters, &'a [u8]),
    AigisSig2Sm3(&'a [u8]),
    #[cfg(feature = "gost")]
    Gost {
        algorithm: Algorithm,
        bytes: &'a [u8],
    },
    #[cfg(feature = "sm")]
    Sm2(sm::verification::BorrowedKey<'a>),
    Decoded(PublicKeyFull),
}
impl PublicKeyMaterial<'_> {
    fn into_public_key(self) -> PublicKey {
        match self {
            Self::AigisSig2Sm3(bytes) => {
                PublicKey(PublicKeyCompact::new(Algorithm::AigisSig2Sm3, bytes))
            }
            Self::MlDsa(parameters, bytes) => {
                PublicKey(PublicKeyCompact::new(parameters.algorithm(), bytes))
            }
            #[cfg(feature = "gost")]
            Self::Gost { algorithm, bytes } => PublicKey(PublicKeyCompact::new(algorithm, bytes)),
            #[cfg(feature = "sm")]
            Self::Sm2(key) => PublicKey(PublicKeyCompact::new(Algorithm::Sm2, key.payload())),
            Self::Decoded(key) => PublicKey::new(key),
        }
    }
}

/// Decoded version of public key (requires more memory).
/// Used only for signature verification.
#[derive(Clone)]
enum PublicKeyFull {
    Ed25519(Ed25519ParsedPublicKey),
    Secp256k1(secp256k1::PublicKey),
    #[cfg(feature = "bls")]
    BlsNormal {
        key: bls::BlsNormalPublicKey,
        bytes: Vec<u8>,
    },
    #[cfg(feature = "bls")]
    BlsSmall {
        key: bls::BlsSmallPublicKey,
        bytes: Vec<u8>,
    },
}
fn parse_public_key_material(
    algorithm: Algorithm,
    payload: &[u8],
) -> Result<PublicKeyMaterial<'_>, ParseError> {
    #[cfg(all(test, feature = "pqc"))]
    record_public_key_validation_call();
    match algorithm {
        Algorithm::Ed25519 => {
            Ed25519ParsedPublicKey::parse_cached(payload).map(PublicKeyFull::Ed25519)
        }
        Algorithm::Secp256k1 => {
            secp256k1::EcdsaSecp256k1Sha256::parse_public_key(payload).map(PublicKeyFull::Secp256k1)
        }
        Algorithm::AigisSig2Sm3 => {
            validate_public_key_structural_envelope(algorithm, payload)?;
            return Ok(PublicKeyMaterial::AigisSig2Sm3(payload));
        }
        Algorithm::MlDsa | Algorithm::MlDsa87 => {
            let parameters =
                MlDsaParameters::for_algorithm(algorithm).expect("matched an ML-DSA algorithm");
            signature::mldsa::validate_public_key(parameters, payload)
                .map_err(signature::mldsa::KeyRejection::into_parse_error)?;
            return Ok(PublicKeyMaterial::MlDsa(parameters, payload));
        }
        #[cfg(feature = "gost")]
        Algorithm::Gost3410_2012_256ParamSetA
        | Algorithm::Gost3410_2012_256ParamSetB
        | Algorithm::Gost3410_2012_256ParamSetC
        | Algorithm::Gost3410_2012_512ParamSetA
        | Algorithm::Gost3410_2012_512ParamSetB => {
            signature::gost::validate_public_key(algorithm, payload)
                .map_err(signature::gost::KeyRejection::into_parse_error)?;
            return Ok(PublicKeyMaterial::Gost {
                algorithm,
                bytes: payload,
            });
        }
        #[cfg(feature = "bls")]
        Algorithm::BlsNormal => {
            bls::BlsNormal::parse_public_key(payload).map(PublicKeyFull::from_bls_normal_key)
        }
        #[cfg(feature = "bls")]
        Algorithm::BlsSmall => bls::BlsSmall::parse_public_key(payload)
            .map(|key| PublicKeyFull::from_bls_small_key(&key)),
        #[cfg(feature = "sm")]
        Algorithm::Sm2 => {
            return sm::verification::BorrowedKey::parse(payload)
                .map(PublicKeyMaterial::Sm2)
                .map_err(sm::verification::KeyRejection::into_parse_error);
        }
        #[cfg(not(feature = "bls"))]
        Algorithm::BlsNormal | Algorithm::BlsSmall => Err(ParseError::UnsupportedImplementation(
            UnsupportedImplementation {
                algorithm,
                operation: CryptoOperation::ParsePublicKey,
            },
        )),
        #[cfg(not(feature = "gost"))]
        Algorithm::Gost3410_2012_256ParamSetA
        | Algorithm::Gost3410_2012_256ParamSetB
        | Algorithm::Gost3410_2012_256ParamSetC
        | Algorithm::Gost3410_2012_512ParamSetA
        | Algorithm::Gost3410_2012_512ParamSetB => Err(ParseError::UnsupportedImplementation(
            UnsupportedImplementation {
                algorithm,
                operation: CryptoOperation::ParsePublicKey,
            },
        )),
        #[cfg(not(feature = "sm"))]
        Algorithm::Sm2 => Err(ParseError::UnsupportedImplementation(
            UnsupportedImplementation {
                algorithm,
                operation: CryptoOperation::ParsePublicKey,
            },
        )),
    }
    .map(PublicKeyMaterial::Decoded)
}
impl PublicKeyFull {
    #[cfg(feature = "bls")]
    fn from_bls_normal_key(key: bls::BlsNormalPublicKey) -> Self {
        let bytes = key.to_bytes();
        Self::BlsNormal { key, bytes }
    }
    #[cfg(feature = "bls")]
    fn from_bls_small_key(key: &bls::BlsSmallPublicKey) -> Self {
        let bytes = key.to_bytes();
        Self::BlsSmall { key: *key, bytes }
    }
    /// Borrow canonical bytes when the decoded key already retains them.
    fn payload(&self) -> Cow<'_, [u8]> {
        match self {
            Self::Ed25519(key) => Cow::Borrowed(key.as_bytes()),
            Self::Secp256k1(key) => Cow::Owned(key.to_sec1_bytes().to_vec()),
            #[cfg(feature = "bls")]
            Self::BlsNormal { bytes, .. } | Self::BlsSmall { bytes, .. } => Cow::Borrowed(bytes),
        }
    }
    fn algorithm(&self) -> Algorithm {
        match self {
            Self::Ed25519(_) => Algorithm::Ed25519,
            Self::Secp256k1(_) => Algorithm::Secp256k1,
            #[cfg(feature = "bls")]
            Self::BlsNormal { .. } => Algorithm::BlsNormal,
            #[cfg(feature = "bls")]
            Self::BlsSmall { .. } => Algorithm::BlsSmall,
        }
    }
}
impl<'a> TryFrom<&'a PublicKeyCompact> for PublicKeyMaterial<'a> {
    type Error = ParseError;
    fn try_from(public_key: &'a PublicKeyCompact) -> Result<Self, Self::Error> {
        parse_public_key_material(public_key.try_algorithm()?, public_key.try_payload()?)
    }
}
/// Encoded version of public key (requires less memory).
/// Any public keys should be stored in such form to reduce memory consumption.
/// In case signature verification is needed, it will be decoded.
///
/// Invariant: `payload` is valid, that is conversion to full form must not give error.
#[derive(Clone, Debug, PartialEq, Eq, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::PublicKeyCompact")]
#[repr(transparent)]
pub struct PublicKeyCompact {
    // First byte corresponds to algorithm
    // Other bytes are payload
    algorithm_and_payload: ConstVec<u8>,
    // This is non-optimized version of this struct:
    // algorithm: Algorithm,
    // payload: ConstVec<u8>,
}

impl Zeroize for PublicKeyCompact {
    fn zeroize(&mut self) {
        let mut bytes = core::mem::take(&mut self.algorithm_and_payload).into_vec();
        bytes.zeroize();
        self.algorithm_and_payload = ConstVec::from(bytes);
    }
}
pub use signature::ed25519::{Ed25519EquationEvidence, Ed25519ParsedPublicKey};
/// Reusable scratch storage for Ed25519 batch verification.
#[derive(Debug, Default)]
pub struct Ed25519BatchScratch<'a> {
    public_keys: Vec<signature::ed25519::PublicKey>,
    signatures: Vec<ed25519_dalek::Signature>,
    miss_messages: Vec<&'a [u8]>,
}
impl Ed25519BatchScratch<'_> {
    /// Clear retained scratch contents while keeping allocated capacity.
    pub fn clear(&mut self) {
        self.public_keys.clear();
        self.signatures.clear();
        self.miss_messages.clear();
    }
}
// Batch verification helpers (deterministic), exposed for admission-time grouping
// across transaction signatures.
/// Parse an Ed25519 public key once for reuse in batch verification.
///
/// # Errors
/// Returns [`Error::Parse`] if the key payload is not a canonical, non-weak Ed25519 public key.
pub fn ed25519_parse_public_key(payload: &[u8]) -> Result<Ed25519ParsedPublicKey, Error> {
    Ed25519ParsedPublicKey::parse_cached(payload).map_err(Error::from)
}
/// Check a fixed Ed25519 public-key candidate against the canonical strict key relation.
///
/// This performs the same canonical-encoding, non-weak-point and prime-order-subgroup checks
/// as [`PublicKey::from_bytes`] for [`Algorithm::Ed25519`], without consulting or populating
/// the parse cache. Success and rejection allocate no key backing or error text.
#[must_use]
pub fn ed25519_public_key_is_valid(candidate: &[u8; 32]) -> bool {
    signature::ed25519::is_strict_encoding(candidate)
}
/// Parse raw Ed25519 signature bytes for admission before storing them as an opaque signature.
///
/// # Errors
/// Returns [`Error::BadSignature`] if the payload length is invalid or the
/// signature `R` component is malformed, non-canonical, small-order, or outside
/// the prime-order subgroup.
/// Returns [`Error::Parse`] if the payload is empty or all zero.
pub fn ed25519_parse_signature(payload: &[u8]) -> Result<Signature, Error> {
    ed25519_validate_signature_encoding(payload).map_err(SignatureEncodingError::into_error)?;
    // TODO: retain the original admission refusal after migrating every owned-parser caller.
    Signature::try_from_bytes_for_admission(payload)
        .map_err(|_| Error::Parse(ParseError::Invalid("invalid Ed25519 signature".to_owned())))
}
/// Parse raw ML-DSA-65 signature bytes for admission before storing them as an opaque signature.
///
/// # Errors
/// Returns [`Error::BadSignature`] if the payload length is invalid or the
/// detached signature encoding is malformed. Returns [`Error::Parse`] if the
/// payload is empty or all zero.
pub fn mldsa65_parse_signature(payload: &[u8]) -> Result<Signature, Error> {
    mldsa65_validate_signature_encoding(payload).map_err(SignatureEncodingError::into_error)?;
    retain_mldsa_signature(payload)
}

/// Retain a raw ML-DSA-87 signature after checking its fixed wire envelope.
///
/// # Errors
/// Returns a parse error for an empty or all-zero payload or a retention refusal,
/// and a bad-signature error for a payload of the wrong length.
pub fn mldsa87_parse_signature(payload: &[u8]) -> Result<Signature, Error> {
    mldsa87_validate_signature_encoding(payload).map_err(SignatureEncodingError::into_error)?;
    retain_mldsa_signature(payload)
}

/// Parse a detached ML-DSA signature under the algorithm named by its signer.
/// The caller must still verify the signature against the key and signed message.
///
/// # Errors
/// Returns an error for a different algorithm or an invalid signature envelope.
pub fn mldsa_parse_signature(algorithm: Algorithm, payload: &[u8]) -> Result<Signature, Error> {
    match algorithm {
        Algorithm::MlDsa => mldsa65_parse_signature(payload),
        Algorithm::MlDsa87 => mldsa87_parse_signature(payload),
        _ => Err(Error::BadSignature),
    }
}

fn retain_mldsa_signature(payload: &[u8]) -> Result<Signature, Error> {
    // TODO: retain the original admission refusal after migrating every owned-parser caller.
    Signature::try_from_bytes_for_admission(payload)
        .map_err(|_| Error::Parse(ParseError::Invalid("invalid ML-DSA signature".to_owned())))
}

/// Parse a detached account signature using its controller's canonical wire size and encoding.
///
/// # Errors
/// Returns a signature or parse error for bytes that cannot represent a signature of this algorithm.
pub fn parse_account_signature(algorithm: Algorithm, bytes: &[u8]) -> Result<Signature, Error> {
    if bytes.len() != algorithm.signature_payload_len() {
        return Err(Error::BadSignature);
    }
    match algorithm {
        Algorithm::Ed25519 => ed25519_parse_signature(bytes),
        Algorithm::MlDsa | Algorithm::MlDsa87 => mldsa_parse_signature(algorithm, bytes),
        _ => Signature::try_from_bytes(bytes).map_err(Error::Parse),
    }
}

/// Verify an externally admitted signature without consulting persistent key
/// or success caches for every admitted signature algorithm.
///
/// BLS uses the same fixed parser and contextual relation as ordinary
/// verification. Public error String materialization is outside that fixed core.
/// GOST uses the shared fixed-width relation and borrows the canonical key bytes.
/// Use [`verify_signature_borrowed`] to retain its typed rejection without
/// materializing the public diagnostic String at this adapter.
///
/// # Errors
/// Returns [`Error::BadSignature`] or a fixed parse error when the signature or
/// public key is invalid for the selected algorithm.
#[doc(hidden)]
pub fn verify_signature_for_admission(
    proof: &Signature,
    public_key: &PublicKey,
    message: &[u8],
) -> Result<(), Error> {
    verify_signature_borrowed(proof, public_key, message)
        .map_err(SignatureVerificationError::into_error)
}
/// Deterministic Ed25519 batch verification wrapper (per-signature).
/// # Errors
/// Returns `Err(Error::BadSignature)` if any `(message, signature, public_key)` tuple fails verification,
/// if the input slices have mismatched lengths, or if the input is empty.
pub fn ed25519_verify_batch_deterministic(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
) -> Result<(), Error> {
    signature::ed25519::Ed25519Sha512::verify_batch_deterministic(messages, signatures, public_keys)
}
/// Deterministic Ed25519 batch verification wrapper using pre-parsed public keys.
///
/// Under the `ecc-batch` feature this uses dalek's deterministic batch verifier.
/// Otherwise it retains ordered per-signature fallback behavior.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if any tuple fails verification, if signatures have invalid
/// length, if the input slices have mismatched lengths, or if the input is empty.
/// Returns `Err(Error::LocalAllocation)` if two or more uncached tuples need scratch that this
/// node cannot reserve; that refusal says nothing about the signatures.
pub fn ed25519_verify_batch_preparsed_deterministic(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
) -> Result<(), Error> {
    let mut scratch = Ed25519BatchScratch::default();
    ed25519_verify_batch_preparsed_deterministic_with_scratch(
        messages,
        signatures,
        public_keys,
        &mut scratch,
    )
}
/// Deterministic Ed25519 batch verification wrapper using pre-parsed public keys and caller scratch.
///
/// Only uncached tuples need verification. A singleton uses one unweighted curve
/// equation. With `ecc-batch`, a mismatch also checks the deterministic weight
/// to preserve the weighted verifier's verdict. Two or more misses share scratch
/// across chunks and bisection probes.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if any tuple fails verification, if signatures have invalid
/// length, if the input slices have mismatched lengths, or if the input is empty.
/// Returns `Err(Error::LocalAllocation)` if two or more uncached tuples need scratch that this
/// node cannot reserve: no tuple was verified or refused, and none is remembered as verified.
pub fn ed25519_verify_batch_preparsed_deterministic_with_scratch<'a>(
    messages: &[&'a [u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
    scratch: &mut Ed25519BatchScratch<'a>,
) -> Result<(), Error> {
    ed25519_verify_batch_preparsed_deterministic_with_scratch_inner(
        messages,
        signatures,
        public_keys,
        scratch,
    )
}
/// Check the original complete batch using any individual strict equations established locally.
/// A complete, exactly matching set may elide arithmetic. A partial or foreign set runs the
/// original verifier over the same ordered chunk. Both paths retain the original scratch
/// reservations and local success-cache state transitions.
///
/// # Errors
/// Returns the same result as [`ed25519_verify_batch_preparsed_deterministic_with_scratch`].
pub fn ed25519_verify_batch_with_equation_evidence<'a>(
    messages: &[&'a [u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
    evidence: &[Option<Ed25519EquationEvidence>],
    scratch: &mut Ed25519BatchScratch<'a>,
) -> Result<(), Error> {
    let all_proven = evidence.len() == messages.len()
        && evidence
            .iter()
            .zip(messages)
            .zip(signatures)
            .zip(public_keys)
            .all(|(((proof, message), signature), key)| {
                proof
                    .as_ref()
                    .is_some_and(|p| p.matches(message, signature, key))
            });
    ed25519_verify_batch_inner(messages, signatures, public_keys, scratch, all_proven)
}
fn ed25519_verify_batch_preparsed_deterministic_with_scratch_inner<'a>(
    messages: &[&'a [u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
    scratch: &mut Ed25519BatchScratch<'a>,
) -> Result<(), Error> {
    ed25519_verify_batch_inner(messages, signatures, public_keys, scratch, false)
}
fn ed25519_verify_batch_inner<'a>(
    messages: &[&'a [u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
    scratch: &mut Ed25519BatchScratch<'a>,
    all_proven: bool,
) -> Result<(), Error> {
    if messages.is_empty()
        || !(messages.len() == signatures.len() && signatures.len() == public_keys.len())
    {
        return Err(Error::BadSignature);
    }
    scratch.clear();
    let mut misses = messages
        .iter()
        .copied()
        .zip(signatures.iter().copied())
        .zip(public_keys)
        .filter(|((message, signature), key)| {
            !signature::ed25519::is_verify_ok_cached(key.as_dalek(), message, signature)
        });
    let Some(first) = misses.next() else {
        return Ok(());
    };
    let Some(second) = misses.next() else {
        let ((message, signature), key) = first;
        if all_proven {
            signature::ed25519::remember_verify_ok(key.as_dalek(), message, signature);
            return Ok(());
        }
        return key.verify_batch_singleton(message, signature);
    };

    for ((message, signature), key) in [first, second].into_iter().chain(misses) {
        let parsed = if all_proven {
            // The strict equation established canonical nonidentity prime-order R and scalar S.
            ed25519_dalek::Signature::try_from(signature).map_err(|_| Error::BadSignature)?
        } else {
            signature::ed25519::Ed25519Sha512::parse_signature(signature)?
        };
        scratch
            .signatures
            .try_reserve(1)
            .map_err(|_| Error::LocalAllocation)?;
        scratch
            .public_keys
            .try_reserve(1)
            .map_err(|_| Error::LocalAllocation)?;
        scratch
            .miss_messages
            .try_reserve(1)
            .map_err(|_| Error::LocalAllocation)?;
        scratch.signatures.push(parsed);
        scratch.public_keys.push(*key.as_dalek());
        scratch.miss_messages.push(message);
    }
    if all_proven {
        for ((message, signature), key) in scratch
            .miss_messages
            .iter()
            .zip(&scratch.signatures)
            .zip(&scratch.public_keys)
        {
            signature::ed25519::remember_verify_ok(key, message, &signature.to_bytes());
        }
        return Ok(());
    }
    signature::ed25519::Ed25519Sha512::verify_batch_preparsed_signatures_uncached(
        &scratch.miss_messages,
        &scratch.signatures,
        &scratch.public_keys,
    )
}
/// Return the lowest-index failing Ed25519 tuple for pre-parsed public keys.
///
/// The search uses the same deterministic batch verifier as
/// [`ed25519_verify_batch_preparsed_deterministic_with_scratch`] and keeps
/// `scratch` reusable across bisection probes. A range whose scratch cannot be
/// reserved ([`Error::LocalAllocation`]) is split like a failing one, and a
/// single tuple reserves none, so the search always finishes: `None` means
/// that no tuple fails its own equation, even when the whole batch was refused
/// locally.
#[must_use]
pub fn ed25519_first_bad_preparsed_deterministic_with_scratch<'a>(
    messages: &[&'a [u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
    scratch: &mut Ed25519BatchScratch<'a>,
) -> Option<(usize, String)> {
    ed25519_first_bad_preparsed_deterministic_with_scratch_inner(
        messages,
        signatures,
        public_keys,
        scratch,
    )
}
fn ed25519_first_bad_preparsed_deterministic_with_scratch_inner<'a>(
    messages: &[&'a [u8]],
    signatures: &[&[u8]],
    public_keys: &[Ed25519ParsedPublicKey],
    scratch: &mut Ed25519BatchScratch<'a>,
) -> Option<(usize, String)> {
    if messages.is_empty()
        || ed25519_verify_batch_preparsed_deterministic_with_scratch_inner(
            messages,
            signatures,
            public_keys,
            scratch,
        )
        .is_ok()
    {
        return None;
    }
    if messages.len() == 1 {
        let detail = ed25519_verify_batch_preparsed_deterministic_with_scratch_inner(
            messages,
            signatures,
            public_keys,
            scratch,
        )
        .expect_err("single invalid Ed25519 item must fail")
        .to_string();
        return Some((0, detail));
    }
    let split = messages.len() / 2;
    let (left_messages, right_messages) = messages.split_at(split);
    let (left_signatures, right_signatures) = signatures.split_at(split);
    let (left_public_keys, right_public_keys) = public_keys.split_at(split);
    ed25519_first_bad_preparsed_deterministic_with_scratch_inner(
        left_messages,
        left_signatures,
        left_public_keys,
        scratch,
    )
    .or_else(|| {
        ed25519_first_bad_preparsed_deterministic_with_scratch_inner(
            right_messages,
            right_signatures,
            right_public_keys,
            scratch,
        )
        .map(|(idx, detail)| (idx + split, detail))
    })
}
/// Deterministic secp256k1 (ECDSA) batch verification wrapper.
/// Currently verifies each signature independently in the given order.
/// The `seed32` parameter is reserved for future deterministic MSM batching.
/// # Errors
/// Returns `Err(Error::BadSignature)` if any `(message, signature, public_key)` tuple fails verification
/// or if the input slices have mismatched lengths or are empty.
pub fn secp256k1_verify_batch_deterministic(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
    seed32: [u8; 32],
) -> Result<(), Error> {
    signature::secp256k1::EcdsaSecp256k1Sha256::verify_batch_deterministic(
        messages,
        signatures,
        public_keys,
        seed32,
    )
}
/// Verify a nonempty batch of detached FIPS 204 signatures for the selected suite.
/// Select [`MlDsaSuite::MlDsa44`], [`MlDsaSuite::MlDsa65`], or [`MlDsaSuite::MlDsa87`].
/// Each signature is checked against its corresponding message and key with an empty context.
/// Runs of two or more byte-identical keys share one prepared public matrix
/// for the duration of that run (at most 65,600 bytes of heap storage).
/// Singletons can be paired by message length for SHAKE calls while retaining
/// independent public matrices, challenge checks and fixed-size scratch.
/// Up to 1,024 singleton keys can share a window when every message is
/// shorter than 70 bytes. Other windows hold up to 128 signatures and
/// 8 MiB of messages. A larger message runs alone. With the `rayon` feature,
/// up to eight participants can start at three singleton keys or 16
/// signatures under a prepared key. An installed multi-worker Rayon pool
/// can also split two short messages under different keys. Larger batches
/// of short messages mix pairs and single checks to balance worker loads.
/// On Apple silicon macOS, `mldsa-metal` can dispatch large short-message
/// windows to the GPU. The host checks each recomputed commitment. A busy
/// or unavailable accelerator, incomplete sampling or a failed check sends
/// the unverified suffix through the CPU verifier.
/// Work in flight can finish after another pair fails.
/// For recurring signers, `pqc_verify_prepared_batch_deterministic` also
/// reuses each signer's public matrix across batches.
///
/// # Errors
/// Returns [`Error::BadSignature`] for empty or mismatched inputs, malformed keys, or
/// invalid signatures. With a disabled verifier a batch inside the key and signature
/// envelopes yields a capability error.
pub fn pqc_verify_batch_deterministic(
    suite: MlDsaSuite,
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
) -> Result<(), Error> {
    if messages.is_empty()
        || messages.len() != signatures.len()
        || messages.len() != public_keys.len()
    {
        return Err(Error::BadSignature);
    }
    // Every member must have the selected suite's wire geometry even when this
    // build cannot check the equations. The first key alone cannot establish that.
    if public_keys.iter().zip(signatures).any(|(key, signature)| {
        key.len() != suite.public_key_len()
            || signature.len() != suite.signature_len()
            || key.iter().all(|&byte| byte == 0)
            || signature.iter().all(|&byte| byte == 0)
    }) {
        return Err(Error::BadSignature);
    }
    #[cfg(feature = "pqc")]
    {
        mldsa_batch::verify(suite, messages, signatures, public_keys)
    }

    #[cfg(not(feature = "pqc"))]
    {
        let algorithm = match suite {
            MlDsaSuite::MlDsa65 => Algorithm::MlDsa,
            MlDsaSuite::MlDsa87 => Algorithm::MlDsa87,
            MlDsaSuite::MlDsa44 => return Err(Error::UnsupportedMlDsaSuite(suite)),
        };
        Err(Error::UnsupportedImplementation(
            UnsupportedImplementation {
                algorithm,
                operation: CryptoOperation::VerifySignature,
            },
        ))
    }
}

/// Verify detached ML-DSA signatures with caller-owned prepared public keys.
///
/// Every position binds one message, signature and key with an empty context.
/// Keys may all be different. Keep the immutable keys across batches and
/// borrow them in the order of the current signers. Preparation is useful
/// when a signer returns. For one-off keys use [`pqc_verify_batch_deterministic`].
///
/// # Errors
/// Returns [`Error::BadSignature`] for an empty batch, mismatched lengths,
/// a key from another suite or any malformed or invalid signature.
#[cfg(feature = "pqc")]
pub fn pqc_verify_prepared_batch_deterministic(
    suite: MlDsaSuite,
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&MlDsaPreparedVerifyingKey],
) -> Result<(), Error> {
    if messages.is_empty()
        || messages.len() != signatures.len()
        || messages.len() != public_keys.len()
        || public_keys.iter().zip(signatures).any(|(key, signature)| {
            key.suite() != suite
                || signature.len() != suite.signature_len()
                || signature.iter().all(|&byte| byte == 0)
        })
    {
        return Err(Error::BadSignature);
    }
    mldsa_batch::verify_prepared(messages, signatures, |i| public_keys[i])
}

/// Deterministic BLS (normal) batch verification wrapper.
/// Verifies each signature independently using `w3f_bls` (public key in G1, signature in G2).
///
/// # Errors
/// Returns `Err(Error::BadSignature)` on empty input, length mismatches, or if any
/// signature or public key fails to parse or verify.
#[cfg(feature = "bls")]
pub fn bls_normal_verify_batch_deterministic(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
    _seed32: [u8; 32],
) -> Result<(), Error> {
    if messages.is_empty()
        || !(messages.len() == signatures.len() && signatures.len() == public_keys.len())
    {
        return Err(Error::BadSignature);
    }
    for ((m, s), pk) in messages
        .iter()
        .zip(signatures.iter())
        .zip(public_keys.iter())
    {
        let vk = signature::bls::BlsNormal::parse_public_key(pk)?;
        signature::bls::BlsNormal::verify(m, s, &vk)?;
    }
    Ok(())
}
/// Deterministic BLS (small) batch verification wrapper.
/// Verifies each signature independently using `w3f_bls` tiny variant.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` on empty input, length mismatches, or if any
/// signature or public key fails to parse or verify.
#[cfg(feature = "bls")]
pub fn bls_small_verify_batch_deterministic(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
    _seed32: [u8; 32],
) -> Result<(), Error> {
    if messages.is_empty()
        || !(messages.len() == signatures.len() && signatures.len() == public_keys.len())
    {
        return Err(Error::BadSignature);
    }
    for ((m, s), pk) in messages
        .iter()
        .zip(signatures.iter())
        .zip(public_keys.iter())
    {
        let vk = signature::bls::BlsSmall::parse_public_key(pk)?;
        signature::bls::BlsSmall::verify(m, s, &vk)?;
    }
    Ok(())
}
#[cfg(feature = "bls")]
const BLS_POP_CACHE_CAPACITY: usize = 8_192;
#[cfg(feature = "bls")]
#[derive(Debug, PartialEq, Eq)]
struct BlsPopCacheKey {
    algorithm: Algorithm,
    public_key: Vec<u8>,
    proof: Vec<u8>,
}
#[cfg(feature = "bls")]
impl BlsPopCacheKey {
    fn matches(&self, algorithm: Algorithm, public_key: &[u8], proof: &[u8]) -> bool {
        self.algorithm == algorithm
            && self.public_key.as_slice() == public_key
            && self.proof.as_slice() == proof
    }
}
/// Process-wide cache of successfully verified BLS proofs of possession.
///
/// The digest is only an index. Every hit is confirmed against the exact
/// algorithm, public-key bytes, and proof bytes retained in its collision
/// bucket, so a digest collision cannot turn an unverified proof into a hit.
/// FIFO eviction keeps memory bounded while allowing two complete 4,096-entry
/// Sumeragi validator snapshots to remain resident.
#[cfg(feature = "bls")]
#[derive(Debug, Default)]
struct BlsPopCache {
    entries: std::collections::BTreeMap<Hash, Vec<Arc<BlsPopCacheKey>>>,
    insertion_order: std::collections::VecDeque<(Hash, Arc<BlsPopCacheKey>)>,
}
#[cfg(feature = "bls")]
impl BlsPopCache {
    fn contains(&self, algorithm: Algorithm, public_key: &[u8], proof: &[u8]) -> bool {
        let digest = bls_pop_cache_digest(algorithm, public_key, proof);
        self.contains_at_digest(digest, algorithm, public_key, proof)
    }
    fn contains_at_digest(
        &self,
        digest: Hash,
        algorithm: Algorithm,
        public_key: &[u8],
        proof: &[u8],
    ) -> bool {
        self.entries.get(&digest).is_some_and(|bucket| {
            bucket
                .iter()
                .any(|entry| entry.matches(algorithm, public_key, proof))
        })
    }
    fn remember(&mut self, algorithm: Algorithm, public_key: &[u8], proof: &[u8]) {
        if self.contains(algorithm, public_key, proof) {
            return;
        }
        while self.insertion_order.len() >= BLS_POP_CACHE_CAPACITY {
            self.evict_oldest();
        }
        let digest = bls_pop_cache_digest(algorithm, public_key, proof);
        let entry = Arc::new(BlsPopCacheKey {
            algorithm,
            public_key: public_key.to_vec(),
            proof: proof.to_vec(),
        });
        self.entries.entry(digest).or_default().push(entry.clone());
        self.insertion_order.push_back((digest, entry));
    }
    fn evict_oldest(&mut self) {
        let Some((digest, entry)) = self.insertion_order.pop_front() else {
            return;
        };
        let remove_bucket = self.entries.get_mut(&digest).is_some_and(|bucket| {
            if let Some(position) = bucket
                .iter()
                .position(|candidate| Arc::ptr_eq(candidate, &entry))
            {
                bucket.remove(position);
            }
            bucket.is_empty()
        });
        if remove_bucket {
            self.entries.remove(&digest);
        }
    }
    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }
}
#[cfg(feature = "bls")]
fn bls_pop_cache() -> &'static Mutex<BlsPopCache> {
    static CACHE: OnceLock<Mutex<BlsPopCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BlsPopCache::default()))
}
#[cfg(feature = "bls")]
fn bls_collect_pks_with_pop<'a>(
    public_keys: &[&'a PublicKey],
    pops: &[&'a [u8]],
    algorithm: Algorithm,
    pop_verify: fn(&PublicKey, &[u8]) -> Result<(), Error>,
) -> Result<Vec<&'a [u8]>, Error> {
    use std::collections::BTreeSet;
    if public_keys.len() != pops.len() || public_keys.is_empty() {
        return Err(Error::BadSignature);
    }
    let mut seen = BTreeSet::new();
    let mut pk_bytes = Vec::with_capacity(public_keys.len());
    for (pk, pop) in public_keys.iter().zip(pops.iter()) {
        let bytes = bls_public_key_payload(pk, algorithm)?;
        if !seen.insert(bytes) {
            return Err(Error::BadSignature);
        }
        pop_verify(pk, pop)?;
        pk_bytes.push(bytes);
    }
    Ok(pk_bytes)
}
#[cfg(feature = "bls")]
fn bls_public_key_payload(pk: &PublicKey, expected: Algorithm) -> Result<&[u8], Error> {
    let (algorithm, payload) = pk.try_to_bytes()?;
    if algorithm != expected {
        return Err(Error::BadSignature);
    }
    Ok(payload)
}
#[cfg(feature = "bls")]
fn bls_pop_cache_key(pk_bytes: &[u8], pop: &[u8]) -> Hash {
    Hash::new_from_chunks(&[pk_bytes, pop])
}
#[cfg(feature = "bls")]
fn bls_pop_cache_digest(algorithm: Algorithm, pk_bytes: &[u8], pop: &[u8]) -> Hash {
    let material = bls_pop_cache_key(pk_bytes, pop);
    Hash::new_from_chunks(&[&[algorithm as u8], material.as_ref()])
}
#[cfg(feature = "bls")]
fn bls_pop_message_hash(pk_bytes: &[u8]) -> [u8; 32] {
    Hash::new_from_chunks(&[POP_DST.as_bytes(), pk_bytes]).into()
}
/// Attempt aggregate verification for BLS (normal) when all messages are identical.
/// Requires a valid Proof-of-Possession (`PoP`) per public key to prevent rogue-key attacks.
/// Aggregate-only check, no per-signature fallback. Deterministic and hardware-stable.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if any signature/public key fails to parse or verify,
/// or if input slice lengths are inconsistent. Public keys must be unique.
#[cfg(feature = "bls")]
pub fn bls_normal_verify_aggregate_same_message(
    message: &[u8],
    signatures: &[&[u8]],
    public_keys: &[&PublicKey],
    pops: &[&[u8]],
) -> Result<(), Error> {
    if signatures.len() != public_keys.len() || signatures.is_empty() {
        return Err(Error::BadSignature);
    }
    let pk_bytes = bls_collect_pks_with_pop(
        public_keys,
        pops,
        Algorithm::BlsNormal,
        bls_normal_pop_verify,
    )?;
    signature::bls::verify_aggregate_same_message_normal(message, signatures, &pk_bytes)
}
/// Attempt aggregate verification for BLS (normal) when all messages are identical.
/// Requires a valid Proof-of-Possession (`PoP`) per public key to prevent rogue-key attacks.
/// Fast path: aggregate-only check, no per-signature fallback.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if any signature/public key fails to parse or verify,
/// or if input slice lengths are inconsistent. Public keys must be unique.
#[cfg(feature = "bls")]
pub fn bls_normal_verify_aggregate_same_message_fast(
    message: &[u8],
    signatures: &[&[u8]],
    public_keys: &[&PublicKey],
    pops: &[&[u8]],
) -> Result<(), Error> {
    if signatures.len() != public_keys.len() || signatures.is_empty() {
        return Err(Error::BadSignature);
    }
    let pk_bytes = bls_collect_pks_with_pop(
        public_keys,
        pops,
        Algorithm::BlsNormal,
        bls_normal_pop_verify,
    )?;
    signature::bls::verify_aggregate_same_message_normal(message, signatures, &pk_bytes)
}
/// Exact verification across distinct messages for BLS (normal).
///
/// Every signature is verified independently against the public key and
/// message at the same index. Same-message inputs must use the PoP-enforcing
/// same-message aggregate helpers.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if any signature/public key fails to parse or verify,
/// if input slice lengths are inconsistent, or if messages are duplicated.
#[cfg(feature = "bls")]
pub fn bls_normal_verify_aggregate_multi_message(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
) -> Result<(), Error> {
    signature::bls::verify_aggregate_multi_message_normal(messages, signatures, public_keys)
}
/// Exact verification across distinct messages for BLS (small).
///
/// Every signature is verified independently against the public key and
/// message at the same index. Same-message inputs must use the PoP-enforcing
/// same-message aggregate helpers.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if any signature/public key fails to parse or verify,
/// if input slice lengths are inconsistent, or if messages are duplicated.
#[cfg(feature = "bls")]
pub fn bls_small_verify_aggregate_multi_message(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
) -> Result<(), Error> {
    signature::bls::verify_aggregate_multi_message_small(messages, signatures, public_keys)
}
/// Attempt aggregate verification for BLS (small) when all messages are identical.
/// Requires a valid Proof-of-Possession (`PoP`) per public key to prevent rogue-key attacks.
/// Aggregate-only check, no per-signature fallback.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if any signature/public key fails to parse or verify,
/// or if input slice lengths are inconsistent. Public keys must be unique.
#[cfg(feature = "bls")]
pub fn bls_small_verify_aggregate_same_message(
    message: &[u8],
    signatures: &[&[u8]],
    public_keys: &[&PublicKey],
    pops: &[&[u8]],
) -> Result<(), Error> {
    if signatures.len() != public_keys.len() || signatures.is_empty() {
        return Err(Error::BadSignature);
    }
    let pk_bytes =
        bls_collect_pks_with_pop(public_keys, pops, Algorithm::BlsSmall, bls_small_pop_verify)?;
    signature::bls::verify_aggregate_same_message_small(message, signatures, &pk_bytes)
}
/// Attempt aggregate verification for BLS (small) when all messages are identical.
/// Requires a valid Proof-of-Possession (`PoP`) per public key to prevent rogue-key attacks.
/// Fast path: aggregate-only check, no per-signature fallback.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if any signature/public key fails to parse or verify,
/// or if input slice lengths are inconsistent. Public keys must be unique.
#[cfg(feature = "bls")]
pub fn bls_small_verify_aggregate_same_message_fast(
    message: &[u8],
    signatures: &[&[u8]],
    public_keys: &[&PublicKey],
    pops: &[&[u8]],
) -> Result<(), Error> {
    if signatures.len() != public_keys.len() || signatures.is_empty() {
        return Err(Error::BadSignature);
    }
    let pk_bytes =
        bls_collect_pks_with_pop(public_keys, pops, Algorithm::BlsSmall, bls_small_pop_verify)?;
    signature::bls::verify_aggregate_same_message_small(message, signatures, &pk_bytes)
}
/// Aggregate BLS (normal) signatures (same-message) into a single signature.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if aggregation fails.
#[cfg(feature = "bls")]
pub fn bls_normal_aggregate_signatures(signatures: &[&[u8]]) -> Result<Vec<u8>, Error> {
    signature::bls::aggregate_same_message_normal(signatures)
}
/// Verify a pre-aggregated BLS (normal) signature for the same-message case against a set of public keys.
/// Requires a valid Proof-of-Possession (`PoP`) per public key to prevent rogue-key attacks.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` on parse/verify failure.
#[cfg(feature = "bls")]
pub fn bls_normal_verify_preaggregated_same_message(
    message: &[u8],
    aggregated_signature: &[u8],
    public_keys: &[&PublicKey],
    pops: &[&[u8]],
) -> Result<(), Error> {
    let pk_bytes = bls_collect_pks_with_pop(
        public_keys,
        pops,
        Algorithm::BlsNormal,
        bls_normal_pop_verify,
    )?;
    signature::bls::verify_preaggregated_same_message_normal(
        message,
        aggregated_signature,
        &pk_bytes,
    )
}
/// Whether 32 bytes encode a point of the Ed25519 curve, so that a private key may exist for them.
/// Solana gives its programs only addresses that encode none.
#[must_use]
pub fn is_ed25519_point(bytes: &[u8; 32]) -> bool {
    curve25519_dalek::edwards::CompressedEdwardsY(*bytes)
        .decompress()
        .is_some()
}
/// Verify a pre-aggregated BLS (normal) signature over one message with the keys of a committee
/// that is already in committed state, given as raw compressed bytes.
///
/// The caller vouches that every key's Proof-of-Possession (`PoP`) was verified when the key was
/// admitted. For keys of any other origin use [`bls_normal_verify_preaggregated_same_message`].
///
/// # Errors
/// Returns `Err(Error::BadSignature)` for no key, a repeated key, or on parse/verify failure.
#[cfg(feature = "bls")]
pub fn bls_normal_verify_committed_same_message(
    message: &[u8],
    aggregated_signature: &[u8],
    public_keys: &[&[u8]],
) -> Result<(), Error> {
    signature::bls::verify_preaggregated_same_message_normal(
        message,
        aggregated_signature,
        public_keys,
    )
}
/// A BLS-normal public key whose Proof-of-Possession (`PoP`) verified, parsed once.
///
/// Each constructor verifies the `PoP` first, so the
/// type witnesses the rogue-key precondition of aggregate verification: consensus verifies a
/// committee member's `PoP` once, when the member is admitted, and then aggregates its key in
/// every certificate without re-checking or re-parsing it.
#[cfg(feature = "bls")]
#[derive(Clone)]
pub struct BlsNormalPopVerifiedKey {
    public_key: PublicKey,
    point: blstrs::G1Affine,
    // Inline canonical public proof bytes preserve exact local admission identity.
    // This is part of the concrete credential layout, not a detached cache owner.
    proof_of_possession: [u8; 96],
}
#[cfg(feature = "bls")]
impl BlsNormalPopVerifiedKey {
    /// Verify `pop` for the BLS-normal key `public_key` and keep the parsed key.
    ///
    /// # Errors
    /// Returns [`Error::BadSignature`] if the key is not BLS-normal or the proof does not
    /// verify, and a parse error for a malformed key.
    pub fn new(public_key: &PublicKey, pop: &[u8]) -> Result<Self, Error> {
        bls_normal_pop_verify(public_key, pop)?;
        let payload = bls_public_key_payload(public_key, Algorithm::BlsNormal)?;
        let point = signature::bls::parsed_normal_key_borrowed(payload)
            .map_err(signature::bls::uncached::Rejection::into_error)?;
        let proof_of_possession = pop.try_into().map_err(|_| Error::BadSignature)?;
        Ok(Self {
            public_key: public_key.clone(),
            point,
            proof_of_possession,
        })
    }
    /// Verify original owned key material without copying it or retaining a cache entry.
    ///
    /// Success moves the same key backing into the credential. Failure returns
    /// that exact original owner with an unformatted rejection. Both outcomes
    /// allocate no Rust heap backing; the caller retains its existing custody.
    ///
    /// # Errors
    /// Returns the original key and typed envelope/parser/relation rejection if
    /// the BLS-normal proof does not verify. No credential is partially admitted.
    pub fn from_owned_uncached(
        public_key: PublicKey,
        pop: &[u8],
    ) -> Result<Self, (PublicKey, SignatureVerificationError)> {
        match signature::admission::verify_bls_normal_pop_key_borrowed(&public_key, pop) {
            Ok(point) => match pop.try_into() {
                Ok(proof_of_possession) => Ok(Self {
                    public_key,
                    point,
                    proof_of_possession,
                }),
                Err(_) => Err((public_key, SignatureVerificationError::bad_signature())),
            },
            Err(error) => Err((public_key, error)),
        }
    }

    /// [`Self::from_owned_uncached`], reusing an exact relation it already verified here.
    ///
    /// The retained point is used only for a BLS-normal key whose complete compressed
    /// key bytes and complete proof bytes equal a relation that passed the uncached
    /// verifier in this process; the verifier is a pure function of those bytes, so the
    /// outcome and point are the ones it would compute again. Every other input runs
    /// the uncached verifier unchanged, with its original rejection, and a success is
    /// retained. Both paths move the same key backing and allocate no Rust heap backing.
    ///
    /// # Errors
    /// Exactly those of [`Self::from_owned_uncached`].
    pub fn from_owned_retained(
        public_key: PublicKey,
        pop: &[u8],
    ) -> Result<Self, (PublicKey, SignatureVerificationError)> {
        if let Some(point) = RetainedBlsNormalRelations::point(&public_key, pop)
            && let Ok(proof_of_possession) = pop.try_into()
        {
            return Ok(Self {
                public_key,
                point,
                proof_of_possession,
            });
        }
        let verified = Self::from_owned_uncached(public_key, pop)?;
        RetainedBlsNormalRelations::retain(&verified);
        Ok(verified)
    }

    /// Whether `pop` is the exact canonical proof retained by this credential.
    ///
    /// This comparison allocates no backing and performs no new verification.
    /// Callers may reuse only their own already verified credential for the same
    /// public key. A different proof still requires ordinary `PoP` verification.
    #[must_use]
    pub fn proof_of_possession_matches(&self, pop: &[u8]) -> bool {
        self.proof_of_possession.as_slice() == pop
    }

    /// The verified public key.
    pub fn public_key(&self) -> &PublicKey {
        &self.public_key
    }
    /// The raw BLS-normal key bytes (the 48-byte compressed G1 point).
    pub fn payload(&self) -> &[u8] {
        // The constructor extracted this payload successfully from the same key.
        self.public_key
            .try_to_bytes()
            .map_or(&[][..], |(_, payload)| payload)
    }
}
/// Capacity of the retained BLS-normal relations: two complete maximal committees.
#[cfg(feature = "bls")]
const BLS_NORMAL_RETAINED_RELATIONS: usize = 64;

/// One BLS-normal `PoP` relation that passed the uncached verifier, with its parsed point.
#[cfg(feature = "bls")]
#[derive(Clone, Copy)]
struct RetainedBlsNormalRelation {
    key: [u8; 48],
    proof: [u8; 96],
    point: blstrs::G1Affine,
}

/// Fixed inline FIFO of exact verified relations; lookup and retention never allocate.
#[cfg(feature = "bls")]
struct RetainedBlsNormalRelations {
    entries: [Option<RetainedBlsNormalRelation>; BLS_NORMAL_RETAINED_RELATIONS],
    next: usize,
}

#[cfg(feature = "bls")]
static RETAINED_BLS_NORMAL_RELATIONS: Mutex<RetainedBlsNormalRelations> =
    Mutex::new(RetainedBlsNormalRelations {
        entries: [None; BLS_NORMAL_RETAINED_RELATIONS],
        next: 0,
    });

#[cfg(feature = "bls")]
impl RetainedBlsNormalRelations {
    /// The point of an exact retained relation for this complete key and proof, if any.
    /// A poisoned store is a miss: the caller then runs the uncached verifier.
    fn point(public_key: &PublicKey, proof: &[u8]) -> Option<blstrs::G1Affine> {
        let Ok((Algorithm::BlsNormal, key)) = public_key.borrowed_parts() else {
            return None;
        };
        let store = RETAINED_BLS_NORMAL_RELATIONS.lock().ok()?;
        store
            .entries
            .iter()
            .flatten()
            .find(|entry| entry.key.as_slice() == key && entry.proof.as_slice() == proof)
            .map(|entry| entry.point)
    }

    /// Retain the relation of a credential the uncached verifier just admitted.
    fn retain(verified: &BlsNormalPopVerifiedKey) {
        let Ok((Algorithm::BlsNormal, key)) = verified.public_key.borrowed_parts() else {
            return;
        };
        let Ok(key) = <[u8; 48]>::try_from(key) else {
            return;
        };
        let Ok(mut store) = RETAINED_BLS_NORMAL_RELATIONS.lock() else {
            return;
        };
        let proof = verified.proof_of_possession;
        if store
            .entries
            .iter()
            .flatten()
            .any(|entry| entry.key == key && entry.proof == proof)
        {
            return;
        }
        let slot = store.next;
        store.entries[slot] = Some(RetainedBlsNormalRelation {
            key,
            proof,
            point: verified.point,
        });
        store.next = (slot + 1) % BLS_NORMAL_RETAINED_RELATIONS;
    }

    #[cfg(test)]
    fn clear() {
        if let Ok(mut store) = RETAINED_BLS_NORMAL_RELATIONS.lock() {
            store.entries = [None; BLS_NORMAL_RETAINED_RELATIONS];
            store.next = 0;
        }
    }
}

#[cfg(feature = "bls")]
impl fmt::Debug for BlsNormalPopVerifiedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BlsNormalPopVerifiedKey")
            .field(&self.public_key)
            .finish()
    }
}
#[cfg(feature = "bls")]
impl PartialEq for BlsNormalPopVerifiedKey {
    fn eq(&self, other: &Self) -> bool {
        self.public_key == other.public_key
    }
}
#[cfg(feature = "bls")]
impl Eq for BlsNormalPopVerifiedKey {}
#[cfg(all(test, feature = "bls"))]
mod bls_retained_relation_tests {
    use super::*;
    use crate::test_allocations::without_allocations;

    fn rejection(
        result: Result<BlsNormalPopVerifiedKey, (PublicKey, SignatureVerificationError)>,
    ) -> String {
        result
            .map(|_| ())
            .map_err(|(_, error)| error.into_error().to_string())
            .unwrap_err()
    }

    #[test]
    fn retained_relation_reuses_only_an_exact_verified_key_and_proof() {
        RetainedBlsNormalRelations::clear();
        let pair = KeyPair::from_seed(b"retained-pop-relation".to_vec(), Algorithm::BlsNormal);
        let proof = bls_normal_pop_prove(pair.private_key()).unwrap();
        assert!(RetainedBlsNormalRelations::point(pair.public_key(), &proof).is_none());
        let uncached =
            BlsNormalPopVerifiedKey::from_owned_uncached(pair.public_key().clone(), &proof)
                .unwrap();
        assert!(
            RetainedBlsNormalRelations::point(pair.public_key(), &proof).is_none(),
            "the uncached verifier retains nothing"
        );

        // A miss verifies, moves the original backing and retains the relation.
        let owned = pair.public_key().clone();
        let backing = owned.borrowed_parts().unwrap().1.as_ptr();
        let first =
            without_allocations(|| BlsNormalPopVerifiedKey::from_owned_retained(owned, &proof))
                .unwrap();
        assert_eq!(first.payload().as_ptr(), backing);
        assert_eq!(first.point, uncached.point);
        assert!(first.proof_of_possession_matches(&proof));
        let next = RETAINED_BLS_NORMAL_RELATIONS.lock().unwrap().next;
        assert_eq!(next, 1);

        // An exact hit imports the same point without allocating; it is retained once.
        let owned = pair.public_key().clone();
        let hit =
            without_allocations(|| BlsNormalPopVerifiedKey::from_owned_retained(owned, &proof))
                .unwrap();
        assert_eq!(hit.point, uncached.point);
        assert_eq!(hit, uncached);
        assert_eq!(RETAINED_BLS_NORMAL_RELATIONS.lock().unwrap().next, next);

        // Any other proof or key runs the uncached verifier with its original error.
        let mut changed = proof.clone();
        changed[17] ^= 1;
        let foreign = KeyPair::from_seed(b"retained-pop-foreign".to_vec(), Algorithm::BlsNormal);
        let small = KeyPair::from_seed(b"retained-pop-small".to_vec(), Algorithm::BlsSmall);
        for (key, offered) in [
            (pair.public_key(), changed.as_slice()),
            (pair.public_key(), &proof[..95]),
            (pair.public_key(), &[][..]),
            (foreign.public_key(), proof.as_slice()),
            (small.public_key(), proof.as_slice()),
        ] {
            let expected = rejection(BlsNormalPopVerifiedKey::from_owned_uncached(
                key.clone(),
                offered,
            ));
            let owned = key.clone();
            let observed = rejection(without_allocations(|| {
                BlsNormalPopVerifiedKey::from_owned_retained(owned, offered)
            }));
            assert_eq!(observed, expected);
        }
        assert_eq!(RETAINED_BLS_NORMAL_RELATIONS.lock().unwrap().next, next);
    }
}
/// Verify ONE pre-aggregated BLS-normal signature over MULTIPLE distinct messages, where the
/// message of each group was signed by every key of that group (e.g. a Sumeragi timeout
/// certificate: its signers grouped by the view of the certificate they carried).
///
/// The keys of each group are aggregated and one multi-pairing checks
/// `e(σ, g) = Π_i e(Σ_{pk ∈ group_i} pk, H(m_i))`.
/// One pairing term per group and one signature term share Miller-loop squarings.
/// Every key carries a verified `PoP` ([`BlsNormalPopVerifiedKey`]), which makes the
/// per-group (same-message) aggregation rogue-key safe; distinct messages across groups need
/// no further precondition.
///
/// # Errors
/// Returns [`Error::BadSignature`] for no group, an empty group, a key repeated inside a group,
/// a message shared by two groups, a group whose keys sum to the identity, a malformed,
/// non-canonical or identity signature, or a failed pairing check.
#[cfg(feature = "bls")]
pub fn bls_normal_verify_preaggregated_multi_message(
    groups: &[(&[&BlsNormalPopVerifiedKey], &[u8])],
    aggregated_signature: &[u8],
) -> Result<(), Error> {
    signature::bls::aggregate_custody::verify_on_stack(groups, aggregated_signature)
        .map_err(SignatureVerificationError::into_error)
}
// Note: small-variant pre-aggregated helpers are not exposed; consensus uses BLS-normal only.
/// Verify BLS-Normal Proof-of-Possession (`PoP`) for a given public key.
/// The `PoP` is a BLS signature over `Hash(POP_DST` || `pk_bytes`) using the same
/// BLS-normal ciphersuite as regular signatures.
/// # Errors
/// Returns `Err(Error::BadSignature)` if the public key is not BLS-normal, the proof
/// cannot be parsed, or verification fails.
#[cfg(feature = "bls")]
pub fn bls_normal_pop_verify(pk: &PublicKey, pop: &[u8]) -> Result<(), Error> {
    let pk_bytes = bls_public_key_payload(pk, Algorithm::BlsNormal)?;
    if bls_pop_cache()
        .lock()
        .is_ok_and(|cache| cache.contains(Algorithm::BlsNormal, pk_bytes, pop))
    {
        return Ok(());
    }
    let vk = signature::bls::BlsNormal::parse_public_key(pk_bytes)?;
    let msg_hashed = bls_pop_message_hash(pk_bytes);
    signature::bls::BlsNormal::verify(&msg_hashed, pop, &vk)?;
    if let Ok(mut cache) = bls_pop_cache().lock() {
        cache.remember(Algorithm::BlsNormal, pk_bytes, pop);
    }
    Ok(())
}
/// Create BLS-Normal Proof-of-Possession for the corresponding public key.
/// This signs `Hash(POP_DST` || `pk_bytes`) with the provided private key.
///
/// # Errors
/// Returns `Err(Error::BadSignature)` if the private key is not BLS-normal.
#[cfg(feature = "bls")]
pub fn bls_normal_pop_prove(sk: &PrivateKey) -> Result<Vec<u8>, Error> {
    use crate::secrecy::ExposeSecret as _;
    match sk.0.expose_secret() {
        PrivateKeyInner::BlsNormal(_inner) => {
            let pk = PublicKey::from_private_key(sk)?;
            let pk_bytes = bls_public_key_payload(&pk, Algorithm::BlsNormal)?;
            let msg_h = bls_pop_message_hash(pk_bytes);
            signature::bls::BlsNormal::try_sign(
                &msg_h,
                match sk.0.expose_secret() {
                    PrivateKeyInner::BlsNormal(v) => v,
                    _ => unreachable!(),
                },
            )
        }
        _ => Err(Error::BadSignature),
    }
}
/// Verify BLS-Small Proof-of-Possession (`PoP`) for a given public key.
/// The `PoP` is a BLS signature over `Hash(POP_DST` || `pk_bytes`) using the BLS-small ciphersuite.
///
/// # Errors
/// Returns [`Error::BadSignature`] if the key is not BLS-Small, the signature is malformed,
/// or verification fails.
#[cfg(feature = "bls")]
pub fn bls_small_pop_verify(pk: &PublicKey, pop: &[u8]) -> Result<(), Error> {
    let pk_bytes = bls_public_key_payload(pk, Algorithm::BlsSmall)?;
    if bls_pop_cache()
        .lock()
        .is_ok_and(|cache| cache.contains(Algorithm::BlsSmall, pk_bytes, pop))
    {
        return Ok(());
    }
    let vk = signature::bls::BlsSmall::parse_public_key(pk_bytes)?;
    let msg_h = bls_pop_message_hash(pk_bytes);
    signature::bls::BlsSmall::verify(&msg_h, pop, &vk)?;
    if let Ok(mut cache) = bls_pop_cache().lock() {
        cache.remember(Algorithm::BlsSmall, pk_bytes, pop);
    }
    Ok(())
}
/// Create BLS-Small Proof-of-Possession for the corresponding public key.
/// This signs `Hash(POP_DST` || `pk_bytes`) with the provided private key.
///
/// # Errors
/// Returns [`Error::BadSignature`] if the private key is not BLS-Small.
#[cfg(feature = "bls")]
pub fn bls_small_pop_prove(sk: &PrivateKey) -> Result<Vec<u8>, Error> {
    use crate::secrecy::ExposeSecret as _;
    match sk.0.expose_secret() {
        PrivateKeyInner::BlsSmall(_inner) => {
            let pk = PublicKey::from_private_key(sk)?;
            let pk_bytes = bls_public_key_payload(&pk, Algorithm::BlsSmall)?;
            let msg_h = bls_pop_message_hash(pk_bytes);
            signature::bls::BlsSmall::try_sign(
                &msg_h,
                match sk.0.expose_secret() {
                    PrivateKeyInner::BlsSmall(v) => v,
                    _ => unreachable!(),
                },
            )
        }
        _ => Err(Error::BadSignature),
    }
}
/// Aggregate-style check for Ed25519: per-signature verification wrapper.
/// # Errors
/// Returns `Err(Error::BadSignature)` if aggregate verification fails for any tuple or the input is empty.
pub fn ed25519_verify_aggregate(
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
) -> Result<(), Error> {
    ed25519_verify_batch_deterministic(messages, signatures, public_keys)
}
/// Verify all individual ML-DSA signatures on shared or distinct messages.
/// The caller supplies one signature and public key per message and selects one suite for the batch.
///
/// # Errors
/// Returns the same errors as [`pqc_verify_batch_deterministic`].
pub fn pqc_verify_aggregate(
    suite: MlDsaSuite,
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[&[u8]],
) -> Result<(), Error> {
    pqc_verify_batch_deterministic(suite, messages, signatures, public_keys)
}
impl PublicKeyCompact {
    fn algorithm_tag(algorithm: Algorithm) -> u8 {
        algorithm as u8
    }
    fn new(algorithm: Algorithm, payload: &[u8]) -> Self {
        Self::from_payload_parts(algorithm, [payload])
    }
    fn from_payload_parts<const N: usize>(algorithm: Algorithm, parts: [&[u8]; N]) -> Self {
        let mut bytes = Vec::with_capacity(1 + parts.iter().map(|part| part.len()).sum::<usize>());
        bytes.push(Self::algorithm_tag(algorithm));
        for part in parts {
            bytes.extend_from_slice(part);
        }
        Self {
            algorithm_and_payload: ConstVec::new(bytes),
        }
    }
    fn try_algorithm(&self) -> Result<Algorithm, ParseError> {
        public_key_input::algorithm(&self.algorithm_and_payload)
            .map_err(PublicKeyEnvelopeError::into_parse_error)
    }
    fn try_payload(&self) -> Result<&[u8], ParseError> {
        public_key_input::payload(&self.algorithm_and_payload)
            .map_err(PublicKeyEnvelopeError::into_parse_error)
    }

    /// Charge original compact bytes before structural inspection; no backend parse.
    fn bounded_encode_structure(&self) -> Result<bool, norito::core::Error> {
        let bytes: &[u8] = self.algorithm_and_payload.as_ref();
        if !norito::core::charge_encode_prewrite(bytes.len())? {
            return Ok(false);
        }
        // Reuse the original fixed-error envelope readers in their original
        // algorithm-before-payload order, without constructing ParseError.
        let algorithm =
            public_key_input::algorithm(bytes).map_err(|_| norito::core::refuse_encode_source())?;
        let payload =
            public_key_input::payload(bytes).map_err(|_| norito::core::refuse_encode_source())?;
        if algorithm == Algorithm::Secp256k1 {
            // Its structural predicate revisits the SEC1 prefix after the
            // all-zero scan; that extra byte visit needs its own precharge.
            norito::core::charge_encode_prewrite(1)?;
        }
        public_key_structural_envelope_reason(algorithm, payload)
            .map_err(|_| norito::core::refuse_encode_source())?;
        Ok(true)
    }

    fn structural_components(&self) -> Result<(Algorithm, &[u8]), ParseError> {
        let algorithm = self.try_algorithm()?;
        let payload = self.try_payload()?;
        validate_public_key_structural_envelope(algorithm, payload)?;
        Ok((algorithm, payload))
    }
}
impl From<PublicKeyFull> for PublicKeyCompact {
    fn from(public_key: PublicKeyFull) -> Self {
        Self::new(public_key.algorithm(), &public_key.payload())
    }
}

impl norito::core::SerializePayload for PublicKeyCompact {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        if !self.bounded_encode_structure()? {
            self.structural_components()
                .map_err(|_| norito::core::Error::Message("invalid public key".to_owned()))?;
        }
        <ConstVec<u8> as norito::core::SerializePayload>::serialize(
            &self.algorithm_and_payload,
            writer,
        )
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        // `algorithm_and_payload` is private and every public constructor and
        // Norito decoder establishes its validity. Encoding and sizing are
        // therefore structural and never reparse cryptographic key material.
        if self.bounded_encode_structure().ok()? {
            // ConstVec sizing visits each byte again, independently of the
            // structural scan; pay before entering that loop as well.
            norito::core::charge_encode_prewrite(self.algorithm_and_payload.len()).ok()?;
        } else {
            self.structural_components().ok()?;
        }
        <ConstVec<u8> as norito::core::SerializePayload>::encoded_len_hint(
            &self.algorithm_and_payload,
        )
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        if self.bounded_encode_structure().ok()? {
            // ConstVec sizing visits each byte again, independently of the
            // structural scan; pay before entering that loop as well.
            norito::core::charge_encode_prewrite(self.algorithm_and_payload.len()).ok()?;
        } else {
            self.structural_components().ok()?;
        }
        <ConstVec<u8> as norito::core::SerializePayload>::encoded_len_exact(
            &self.algorithm_and_payload,
        )
    }
}

/// Public key used in signatures.
///
/// Its serialized form (via serde `Serialize`/`Deserialize`, plus [`fmt::Display`] and [`FromStr`]) is
/// represented as a [multihash](https://www.multiformats.io/multihash/) string.
/// [`FromStr`] also accepts an algorithm-prefixed form like
/// `"ed25519:<multihash-hex>"` for clarity in JSON. [`fmt::Display`] returns
/// the bare multihash hex. Multihash hex is canonical: varint bytes are
/// lowercase hex and payload bytes are uppercase hex; parsing rejects
/// non-canonical casing and `0x` prefixes.
/// For example:
///
/// ```
/// use iroha_crypto::{PublicKey, Algorithm};
///
/// let key = PublicKey::from_hex(
///     Algorithm::Ed25519,
///     "1509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4",
/// )
/// .unwrap();
///
/// assert_eq!(
///     format!("{key}"),
///     "ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4"
/// );
/// ```
#[derive(Clone, PartialEq, Eq, TypeId, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::PublicKey")]
#[repr(transparent)]
pub struct PublicKey(PublicKeyCompact);
impl PublicKey {
    fn new(inner: PublicKeyFull) -> Self {
        Self(inner.into())
    }
    /// Wipe the compact key bytes before discarding a confidential copy.
    ///
    /// The key intentionally becomes invalid and must not be used after this
    /// call. This is for restricted plaintext containers whose account or
    /// authorization identifiers are confidential even though public keys are
    /// not secrets in ordinary ledger state.
    pub fn zeroize_for_confidential_discard(&mut self) {
        self.0.zeroize();
    }
    /// Creates a new public key from raw bytes received from elsewhere.
    ///
    /// Ed25519 input must be a canonical encoding of a non-small-order point in the prime-order
    /// subgroup. This keeps every accepted account key in the same strict verification domain and
    /// rejects mixed-torsion encodings before they enter consensus state.
    ///
    /// # Errors
    ///
    /// Fails if public key parsing fails
    pub fn from_bytes(algorithm: Algorithm, payload: &[u8]) -> Result<Self, ParseError> {
        // Validate that `payload` is valid before constructing the key.
        parse_public_key_material(algorithm, payload).map(PublicKeyMaterial::into_public_key)
    }
    /// Derive a public key from private-key material.
    ///
    /// # Errors
    ///
    /// Returns [`Error::KeyGen`] when public-key derivation fails for algorithms
    /// whose private-key encodings contain consistency-checked public material.
    #[cfg_attr(
        not(any(feature = "pqc", feature = "gost", feature = "bls", feature = "sm")),
        expect(
            clippy::unnecessary_wraps,
            reason = "enabled algorithms require fallible derivation; reduced builds retain the same typed operation"
        )
    )]
    pub fn from_private_key(private_key: &PrivateKey) -> Result<Self, Error> {
        use crate::secrecy::ExposeSecret;
        let inner = match private_key.0.expose_secret() {
            PrivateKeyInner::Ed25519(secret) => {
                return Ok(Self(PublicKeyCompact::new(
                    Algorithm::Ed25519,
                    secret.verifying_key().as_bytes(),
                )));
            }
            PrivateKeyInner::Secp256k1(secret) => PublicKeyFull::Secp256k1(
                secp256k1::EcdsaSecp256k1Sha256::keypair(KeyGenOption::FromPrivateKey(
                    secret.clone(),
                ))
                .0,
            ),
            #[cfg(feature = "pqc")]
            PrivateKeyInner::AigisSig2Sm3(key) => return Ok(key.public.clone()),
            #[cfg(feature = "pqc")]
            PrivateKeyInner::MlDsa(secret) => {
                return secret.public_key();
            }
            #[cfg(feature = "gost")]
            PrivateKeyInner::Gost { algorithm, secret } => {
                let derived = signature::gost::derive_public_key(*algorithm, secret)
                    .map_err(|err| Error::KeyGen(err.to_string()))?;
                return Ok(Self(PublicKeyCompact::new(*algorithm, derived.as_bytes())));
            }
            #[cfg(feature = "bls")]
            PrivateKeyInner::BlsNormal(secret) => PublicKeyFull::from_bls_normal_key(
                bls::BlsNormal::derive_public_key(secret)
                    .map_err(|err| Error::KeyGen(err.to_string()))?,
            ),
            #[cfg(feature = "bls")]
            PrivateKeyInner::BlsSmall(secret) => PublicKeyFull::from_bls_small_key(
                &bls::BlsSmall::derive_public_key(secret)
                    .map_err(|err| Error::KeyGen(err.to_string()))?,
            ),
            #[cfg(feature = "sm")]
            PrivateKeyInner::Sm2(key) => {
                return key
                    .try_compact_public_key()
                    .map_err(|err| Error::KeyGen(err.to_string()));
            }
        };
        Ok(Self::new(inner))
    }
    /// Extracts raw bytes from the public key, copying the payload.
    ///
    /// `into_bytes()` without copying is not provided because underlying crypto
    /// libraries do not provide move functionality.
    pub fn to_bytes(&self) -> (Algorithm, &[u8]) {
        self.try_to_bytes().expect("Invalid PublicKey::to_bytes")
    }
    /// Construct from hex encoded string. A shorthand over [`Self::from_bytes`].
    ///
    /// # Errors
    ///
    /// - If the given payload is not hex encoded
    /// - If the given payload is not a valid private key
    pub fn from_hex(algorithm: Algorithm, payload: impl AsRef<str>) -> Result<Self, ParseError> {
        #[cfg(feature = "sm")]
        if algorithm == Algorithm::Sm2 {
            let pairs = raw_hex_pairs(payload.as_ref().as_bytes())?;
            // Decode the envelope directly behind its retained algorithm tag.
            // A failed point or identifier check still wipes the decoded buffer.
            let mut bytes = Zeroizing::new(vec![0; 1 + pairs.len()]);
            let (tag, envelope) = bytes.split_first_mut().expect("allocated algorithm tag");
            *tag = PublicKeyCompact::algorithm_tag(algorithm);
            multihash::decode_hex_pairs(pairs, envelope);
            parse_public_key_material(algorithm, envelope)?;
            return Ok(Self(PublicKeyCompact {
                algorithm_and_payload: ConstVec::new(core::mem::take(&mut *bytes)),
            }));
        }
        let payload = Zeroizing::new(hex_decode(payload.as_ref())?);
        Self::from_bytes(algorithm, payload.as_slice())
    }
    /// Fallibly get the digital signature algorithm of the public key.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError`] if the compact public-key state is missing its
    /// algorithm tag or contains an unknown tag.
    pub fn try_algorithm(&self) -> Result<Algorithm, ParseError> {
        self.0.try_algorithm()
    }
    /// Get the digital signature algorithm of the public key.
    ///
    /// # Panics
    ///
    /// Panics if the compact public-key state is malformed. Use
    /// [`Self::try_algorithm`] in fallible paths.
    pub fn algorithm(&self) -> Algorithm {
        self.try_algorithm().expect("Invalid PublicKey::algorithm")
    }
}

impl Zeroize for PublicKey {
    fn zeroize(&mut self) {
        self.zeroize_for_confidential_discard();
    }
}
impl PublicKey {
    /// Fallibly clone a previously validated compact key for an admitted
    /// ownership boundary without consulting backend parse caches.
    ///
    /// # Errors
    ///
    /// Returns a decode-resource or allocation error if the exact compact
    /// destination cannot be admitted.
    #[doc(hidden)]
    pub fn try_clone_for_admission(&self) -> Result<Self, norito::core::Error> {
        let (algorithm, payload) = self
            .structural_components()
            .map_err(|_| norito::core::Error::Message("invalid public key".to_owned()))?;
        PublicKeyCompact::try_new_for_decode(algorithm, payload).map(Self)
    }

    fn structural_components(&self) -> Result<(Algorithm, &[u8]), ParseError> {
        self.0.structural_components()
    }

    /// Format as a canonical bare multihash hex string.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError`] if the public-key payload cannot be encoded as a
    /// canonical multihash string.
    pub fn try_to_multihash_string(&self) -> Result<String, ParseError> {
        // Public constructors and decoders establish the compact-key
        // invariant. Formatting can therefore use the retained canonical
        // bytes directly without consulting algorithm-specific parse caches.
        let (algorithm, payload) = self.structural_components()?;
        multihash::encode_public_key_parts(algorithm, false, [payload])
    }
    fn malformed_compact_marker(&self) -> String {
        format!(
            "invalid-public-key:{}",
            hex::encode(self.0.algorithm_and_payload.as_ref())
        )
    }
    fn normalize_lossy(&self) -> String {
        self.try_to_multihash_string()
            .unwrap_or_else(|_| self.malformed_compact_marker())
    }
    /// Fallibly format as an algorithm-prefixed multihash string (e.g., "ed25519:...").
    ///
    /// # Errors
    ///
    /// Returns [`ParseError`] if the public-key payload cannot be encoded as a
    /// canonical multihash string.
    pub fn try_to_prefixed_string(&self) -> Result<String, ParseError> {
        let (algorithm, payload) = self.structural_components()?;
        multihash::encode_public_key_parts(algorithm, true, [payload])
    }
    /// Format as an algorithm-prefixed multihash string (e.g., "ed25519:...").
    pub fn to_prefixed_string(&self) -> String {
        self.try_to_prefixed_string()
            .unwrap_or_else(|_| self.malformed_compact_marker())
    }
}

impl core::hash::Hash for PublicKey {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        match self.try_to_bytes() {
            Ok(bytes) => bytes.hash(state),
            Err(_) => self.0.algorithm_and_payload.hash(state),
        }
    }
}
impl PartialOrd for PublicKey {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for PublicKey {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        match (self.try_to_bytes(), other.try_to_bytes()) {
            (Ok(left), Ok(right)) => left.cmp(&right),
            (Err(_), Err(_)) => self
                .0
                .algorithm_and_payload
                .cmp(&other.0.algorithm_and_payload),
            (Ok(_), Err(_)) => core::cmp::Ordering::Less,
            (Err(_), Ok(_)) => core::cmp::Ordering::Greater,
        }
    }
}
// Bridge Norito slice-based decoding for PublicKey to the codec decoder.
// This allows containers (Vec/Option) using PublicKey elements to decode via
// `norito::core::DecodeFromSlice` without re-implementing deep decoders.
impl<'a> norito::core::DecodeFromSlice<'a> for PublicKey {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        <PublicKeyCompact as norito::core::DecodeFromSlice>::decode_from_slice(bytes)
            .map(|(compact, used)| (Self(compact), used))
    }
}
impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // This could be simplified using `f.field_with` when `debug_closure_helpers` feature become stable
        struct Helper {
            algorithm: Algorithm,
            normalized: String,
        }
        impl fmt::Debug for Helper {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(self.algorithm.as_static_str())
                    .field(&self.normalized)
                    .finish()
            }
        }
        match self.try_algorithm() {
            Ok(algorithm) => {
                let helper = Helper {
                    algorithm,
                    normalized: self.normalize_lossy(),
                };
                f.debug_tuple("PublicKey").field(&helper).finish()
            }
            Err(err) => f
                .debug_struct("PublicKey")
                .field("invalid", &err.to_string())
                .field(
                    "raw_compact",
                    &hex::encode(self.0.algorithm_and_payload.as_ref()),
                )
                .finish(),
        }
    }
}
impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Ok((algorithm, payload)) = self.structural_components() {
            fmt::Display::fmt(&PublicKeyText::new(algorithm, payload), f)
        } else {
            f.write_str("invalid-public-key:")?;
            for byte in self.0.algorithm_and_payload.as_ref() {
                write!(f, "{byte:02x}")?;
            }
            Ok(())
        }
    }
}

fn fmt_lower_varint_hex(mut value: u64, output: &mut fmt::Formatter<'_>) -> fmt::Result {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        write!(output, "{byte:02x}")?;
        if value == 0 {
            return Ok(());
        }
    }
}
impl norito::json::JsonSerialize for PublicKey {
    fn json_serialize(&self, out: &mut String) {
        let normalized = self.normalize_lossy();
        norito::json::JsonSerialize::json_serialize(&normalized, out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        let (algorithm, payload) = self
            .structural_components()
            .map_err(|_| norito::json::BoundedJsonError::Unsupported)?;
        out.push('"')?;
        write_lower_varint_hex(multihash::public_key_digest_function(algorithm), out)?;
        write_lower_varint_hex(payload.len() as u64, out)?;
        for byte in payload {
            write_hex_byte(*byte, b"0123456789ABCDEF", out)?;
        }
        out.push('"')
    }
}
impl norito::json::JsonDeserialize for PublicKey {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        let value: String = norito::json::JsonDeserialize::json_deserialize(parser)?;
        Self::from_canonical_str_for_decode(&value).map_err(public_key_json_decode_error)
    }

    fn json_from_value(value: &norito::json::Value) -> Result<Self, norito::json::Error> {
        let norito::json::Value::String(value) = value else {
            return Err(norito::json::Error::Message(
                "invalid public key".to_owned(),
            ));
        };
        Self::from_canonical_str_for_decode(value).map_err(public_key_json_decode_error)
    }
}
impl norito::json::JsonObjectKey for PublicKey {
    fn visit_json_key_text<E>(
        &self,
        mut visitor: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        let canonical = self.normalize_lossy();
        visitor(&canonical)
    }

    fn visit_json_key_text_checked(
        &self,
        visitor: impl FnMut(&str) -> Result<(), norito::json::BoundedJsonError>,
    ) -> Result<(), norito::json::BoundedJsonError> {
        self.structural_components()
            .map_err(|_| norito::json::BoundedJsonError::Unsupported)?;
        norito::json::visit_json_display_text(self, visitor)
    }
}
impl norito::json::JsonObjectKeyOwned for PublicKey {
    fn from_json_key_text(key: &str) -> Result<Self, norito::json::Error> {
        Self::from_canonical_str_for_decode(key).map_err(public_key_json_decode_error)
    }
}

fn public_key_json_decode_error(error: norito::core::Error) -> norito::json::Error {
    if error.is_decode_resource_limit()
        || matches!(error, norito::core::Error::UnsupportedFeature(_))
    {
        norito::json::Error::from_decode_resource(error)
    } else {
        norito::json::Error::Message("invalid public key".to_owned())
    }
}
fn write_lower_varint_hex(
    mut value: u64,
    out: &mut dyn norito::json::JsonWriteSink,
) -> Result<(), norito::json::BoundedJsonError> {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        write_hex_byte(byte, b"0123456789abcdef", out)?;
        if value == 0 {
            return Ok(());
        }
    }
}
fn write_hex_byte(
    byte: u8,
    alphabet: &[u8; 16],
    out: &mut dyn norito::json::JsonWriteSink,
) -> Result<(), norito::json::BoundedJsonError> {
    out.push(char::from(alphabet[usize::from(byte >> 4)]))?;
    out.push(char::from(alphabet[usize::from(byte & 0x0f)]))
}
impl norito::json::JsonDeserialize for PrivateKey {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        let value: String = norito::json::JsonDeserialize::json_deserialize(parser)?;
        value.parse().map_err(ParseError::into_json_error)
    }
}
impl FromStr for PublicKey {
    type Err = ParseError;
    fn from_str(key: &str) -> Result<Self, Self::Err> {
        multihash::with_public_key_str(key, Self::from_bytes)
    }
}

impl norito::core::SerializePayload for PublicKey {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        norito::core::SerializePayload::serialize(&self.0, writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        // See `PublicKeyCompact`: the private invariant makes both sizing and
        // serialization structural and free of cryptographic reparsing.
        norito::core::SerializePayload::encoded_len_hint(&self.0)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_exact(&self.0)
    }
}

impl<'de> norito::core::DeserializePayload<'de> for PublicKey {
    fn deserialize(archived: &'de norito::core::Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("PublicKey decode")
    }
    fn try_deserialize(
        archived: &'de norito::core::Archived<Self>,
    ) -> Result<Self, norito::core::Error> {
        let archived_compact = archived.cast::<PublicKeyCompact>();
        PublicKeyCompact::try_deserialize(archived_compact).map(Self)
    }
}
impl IntoSchema for PublicKey {
    fn type_name() -> String {
        Self::id()
    }
    fn update_schema_map(metamap: &mut MetaMap) {
        if !metamap.contains_key::<Self>() {
            if !metamap.contains_key::<Algorithm>() {
                <Algorithm as iroha_schema::IntoSchema>::update_schema_map(metamap);
            }
            if !metamap.contains_key::<ConstVec<u8>>() {
                <ConstVec<u8> as iroha_schema::IntoSchema>::update_schema_map(metamap);
            }
            metamap.insert::<Self>(Metadata::Struct(NamedFieldsMeta {
                declarations: vec![
                    Declaration {
                        name: String::from("algorithm"),
                        ty: core::any::TypeId::of::<Algorithm>(),
                    },
                    Declaration {
                        name: String::from("payload"),
                        ty: core::any::TypeId::of::<ConstVec<u8>>(),
                    },
                ],
            }));
        }
    }
}
impl From<PrivateKey> for PublicKey {
    fn from(private_key: PrivateKey) -> Self {
        Self::from_private_key(&private_key)
            .expect("deriving a public key from a private key should succeed for valid keys")
    }
}
#[derive(Clone)]
#[cfg(feature = "pqc")]
enum MlDsaSecretKey {
    Dsa65(Arc<MlDsaSecretKeyInner<ML_DSA_65_SECRET_KEY_BYTES>>),
    Dsa87(Arc<MlDsaSecretKeyInner<ML_DSA_87_SECRET_KEY_BYTES>>),
}
#[cfg(feature = "pqc")]
struct MlDsaSecretKeyInner<const N: usize> {
    secret: [u8; N],
}
#[cfg(feature = "pqc")]
impl<const N: usize> MlDsaSecretKeyInner<N> {
    fn from_slice(bytes: &[u8]) -> Result<Arc<Self>, ParseError> {
        let array: &[u8; N] = bytes
            .try_into()
            .map_err(|_| ParseError::Invalid("invalid ML-DSA secret key length".to_owned()))?;
        // Allocate the final owner before copying any expanded signing material.
        let mut owner = Arc::new(Self { secret: [0; N] });
        Arc::get_mut(&mut owner)
            .expect("fresh secret allocation")
            .secret
            .copy_from_slice(array);
        Ok(owner)
    }
}
#[cfg(feature = "pqc")]
impl MlDsaSecretKey {
    fn from_bytes(parameters: MlDsaParameters, bytes: &[u8]) -> Result<Self, ParseError> {
        // Recovery includes strict secret validation. Check Iroha's public
        // envelope on the same result, without retaining a second key.
        let public = soranet_pq::mldsa_public_key_from_secret_key(parameters.backend(), bytes)
            .map_err(|err| ParseError::Invalid(err.to_string()))?;
        parse_public_key_material(parameters.algorithm(), &public)
            .map_err(|err| ParseError::Invalid(Error::KeyGen(err.to_string()).to_string()))?;
        Self::copy_validated(parameters, bytes)
    }
    // Only after strict import above or directly from the checked backend generator.
    fn copy_validated(parameters: MlDsaParameters, bytes: &[u8]) -> Result<Self, ParseError> {
        match parameters {
            MlDsaParameters::Dsa65 => MlDsaSecretKeyInner::from_slice(bytes).map(Self::Dsa65),
            MlDsaParameters::Dsa87 => MlDsaSecretKeyInner::from_slice(bytes).map(Self::Dsa87),
        }
    }
    fn parameters(&self) -> MlDsaParameters {
        match self {
            Self::Dsa65(_) => MlDsaParameters::Dsa65,
            Self::Dsa87(_) => MlDsaParameters::Dsa87,
        }
    }
    fn as_secret(&self) -> &[u8] {
        match self {
            Self::Dsa65(key) => &key.secret,
            Self::Dsa87(key) => &key.secret,
        }
    }
    fn public_key(&self) -> Result<PublicKey, Error> {
        mldsa_seed::derivation::public_key_from_secret(self.parameters(), self.as_secret())
    }
    fn to_vec(&self) -> Vec<u8> {
        self.as_secret().to_vec()
    }
    fn try_sign(&self, payload: &[u8]) -> Result<Vec<u8>, Error> {
        self.try_sign_with_context(&[], payload)
    }
    fn try_sign_with_context(&self, context: &[u8], payload: &[u8]) -> Result<Vec<u8>, Error> {
        let mut rng = rand::rngs::SysRng;
        self.try_sign_with_context_and_rng(context, payload, &mut rng)
    }
    #[cfg(test)]
    fn try_sign_with_rng<R: rand_core::TryCryptoRng + ?Sized>(
        &self,
        payload: &[u8],
        rng: &mut R,
    ) -> Result<Vec<u8>, Error> {
        self.try_sign_with_context_and_rng(&[], payload, rng)
    }
    fn try_sign_with_context_and_rng<R: rand_core::TryCryptoRng + ?Sized>(
        &self,
        context: &[u8],
        payload: &[u8],
        rng: &mut R,
    ) -> Result<Vec<u8>, Error> {
        self.sign_with(context, |suite, secret| {
            soranet_pq::sign_mldsa_from_rng(suite, secret, context, payload, rng)
        })
    }
    fn try_sign_with_context_and_hedged_rng(
        &self,
        context: &[u8],
        payload: &[u8],
        rng: &mut soranet_pq::HedgedChaCha20Rng,
    ) -> Result<Vec<u8>, Error> {
        self.sign_with(context, |suite, secret| {
            soranet_pq::sign_mldsa(suite, secret, context, payload, rng)
        })
    }
    fn sign_with(
        &self,
        context: &[u8],
        sign: impl FnOnce(
            soranet_pq::MlDsaSuite,
            &[u8],
        ) -> Result<soranet_pq::MlDsaSignature, soranet_pq::MlDsaError>,
    ) -> Result<Vec<u8>, Error> {
        let secret = self.as_secret();
        // Both backend signers check the secret before drawing coins. The
        // public seed rho starts both FIPS 204 encodings, so only a zero rho
        // can require Iroha's additional all-zero public-key rejection.
        // On overlong contexts keep the original key-first error precedence.
        if secret.starts_with(&[0; 32]) || context.len() > usize::from(u8::MAX) {
            self.public_key()
                .map_err(|err| Error::Signing(err.to_string()))?;
        }
        sign(self.parameters().backend(), secret)
            .map(soranet_pq::MlDsaSignature::into_bytes)
            .map_err(|err| match err {
                soranet_pq::MlDsaError::SecretKeyMismatch { .. } => {
                    Error::Signing(Error::KeyGen(err.to_string()).to_string())
                }
                _ => Error::Signing(err.to_string()),
            })
    }
    #[cfg(test)]
    fn strong_count(&self) -> usize {
        match self {
            Self::Dsa65(key) => Arc::strong_count(key),
            Self::Dsa87(key) => Arc::strong_count(key),
        }
    }
}
#[cfg(feature = "pqc")]
impl PartialEq for MlDsaSecretKey {
    fn eq(&self, other: &Self) -> bool {
        bool::from(subtle::ConstantTimeEq::ct_eq(
            self.as_secret(),
            other.as_secret(),
        ))
    }
}
#[cfg(feature = "pqc")]
impl Eq for MlDsaSecretKey {}
#[cfg(feature = "pqc")]
impl ZeroizeOnDrop for MlDsaSecretKey {}
#[cfg(feature = "pqc")]
fn zeroize_mldsa_secret_key(secret: &mut [u8]) {
    zeroize::Zeroize::zeroize(secret);
}
#[cfg(feature = "pqc")]
impl<const N: usize> Drop for MlDsaSecretKeyInner<N> {
    fn drop(&mut self) {
        zeroize_mldsa_secret_key(&mut self.secret);
    }
}
#[derive(Clone)]
#[allow(variant_size_differences, clippy::large_enum_variant)]
enum PrivateKeyInner {
    Ed25519(ed25519::PrivateKey),
    Secp256k1(secp256k1::PrivateKey),
    #[cfg(feature = "pqc")]
    MlDsa(MlDsaSecretKey),
    #[cfg(feature = "pqc")]
    AigisSig2Sm3(signature::aigis::SigningKey),
    #[cfg(feature = "gost")]
    Gost {
        algorithm: Algorithm,
        secret: signature::gost::PrivateKey,
    },
    #[cfg(feature = "sm")]
    Sm2(sm::Sm2PrivateKey),
    #[cfg(feature = "bls")]
    BlsNormal(bls::BlsNormalPrivateKey),
    #[cfg(feature = "bls")]
    BlsSmall(bls::BlsSmallPrivateKey),
}
/// Private Key used in signatures.
#[derive(Clone)]
#[allow(variant_size_differences)]
pub struct PrivateKey(Box<Secret<PrivateKeyInner>>);
#[allow(unsafe_code)]
unsafe impl Send for PrivateKey {}
#[allow(unsafe_code)]
unsafe impl Sync for PrivateKey {}
impl PartialEq for PrivateKey {
    fn eq(&self, other: &Self) -> bool {
        use crate::secrecy::ExposeSecret;
        #[cfg(feature = "bls")]
        use subtle::ConstantTimeEq as _;
        match (self.0.expose_secret(), other.0.expose_secret()) {
            (PrivateKeyInner::Ed25519(l), PrivateKeyInner::Ed25519(r)) => l == r,
            (PrivateKeyInner::Secp256k1(l), PrivateKeyInner::Secp256k1(r)) => l == r,
            #[cfg(feature = "pqc")]
            (PrivateKeyInner::MlDsa(l), PrivateKeyInner::MlDsa(r)) => l == r,
            #[cfg(feature = "pqc")]
            (PrivateKeyInner::AigisSig2Sm3(l), PrivateKeyInner::AigisSig2Sm3(r)) => bool::from(
                subtle::ConstantTimeEq::ct_eq(l.seed.as_slice(), r.seed.as_slice()),
            ),
            #[cfg(feature = "gost")]
            (
                PrivateKeyInner::Gost {
                    algorithm: la,
                    secret: ls,
                },
                PrivateKeyInner::Gost {
                    algorithm: ra,
                    secret: rs,
                },
            ) => la == ra && ls == rs,
            #[cfg(feature = "bls")]
            (PrivateKeyInner::BlsNormal(l), PrivateKeyInner::BlsNormal(r)) => {
                bool::from(l.as_bytes().ct_eq(r.as_bytes()))
            }
            #[cfg(feature = "bls")]
            (PrivateKeyInner::BlsSmall(l), PrivateKeyInner::BlsSmall(r)) => {
                bool::from(l.as_bytes().ct_eq(r.as_bytes()))
            }
            #[cfg(feature = "sm")]
            (PrivateKeyInner::Sm2(l), PrivateKeyInner::Sm2(r)) => l == r,
            _ => false,
        }
    }
}
impl Eq for PrivateKey {}
fn zeroizing_secret_bytes_to_vec<T>(bytes: T) -> Vec<u8>
where
    T: AsRef<[u8]> + Zeroize,
{
    let bytes = Zeroizing::new(bytes);
    bytes.as_ref().to_vec()
}
impl PrivateKey {
    /// Creates a new public key from raw bytes received from elsewhere
    ///
    /// # Errors
    ///
    /// - If the given payload is not a valid private key for the given digest function
    pub fn from_bytes(algorithm: Algorithm, payload: &[u8]) -> Result<Self, ParseError> {
        match algorithm {
            Algorithm::Ed25519 => {
                ed25519::Ed25519Sha512::parse_private_key(payload).map(PrivateKeyInner::Ed25519)
            }
            Algorithm::Secp256k1 => secp256k1::EcdsaSecp256k1Sha256::parse_private_key(payload)
                .map(PrivateKeyInner::Secp256k1),
            #[cfg(feature = "pqc")]
            Algorithm::AigisSig2Sm3 => {
                signature::aigis::SigningKey::from_seed(payload).map(PrivateKeyInner::AigisSig2Sm3)
            }
            #[cfg(feature = "pqc")]
            Algorithm::MlDsa | Algorithm::MlDsa87 => MlDsaSecretKey::from_bytes(
                MlDsaParameters::for_algorithm(algorithm).expect("matched an ML-DSA algorithm"),
                payload,
            )
            .map(PrivateKeyInner::MlDsa),
            #[cfg(feature = "gost")]
            Algorithm::Gost3410_2012_256ParamSetA
            | Algorithm::Gost3410_2012_256ParamSetB
            | Algorithm::Gost3410_2012_256ParamSetC
            | Algorithm::Gost3410_2012_512ParamSetA
            | Algorithm::Gost3410_2012_512ParamSetB => {
                signature::gost::parse_private_key(algorithm, payload)
                    .map(|secret| PrivateKeyInner::Gost { algorithm, secret })
            }
            #[cfg(feature = "sm")]
            Algorithm::Sm2 => sm::decode_sm2_private_key_payload(payload).map(PrivateKeyInner::Sm2),
            #[cfg(feature = "bls")]
            Algorithm::BlsNormal => {
                bls::BlsNormal::parse_private_key(payload).map(PrivateKeyInner::BlsNormal)
            }
            #[cfg(feature = "bls")]
            Algorithm::BlsSmall => {
                bls::BlsSmall::parse_private_key(payload).map(PrivateKeyInner::BlsSmall)
            }
            #[cfg(not(feature = "pqc"))]
            Algorithm::MlDsa | Algorithm::MlDsa87 | Algorithm::AigisSig2Sm3 => Err(
                ParseError::UnsupportedImplementation(UnsupportedImplementation {
                    algorithm,
                    operation: CryptoOperation::ParsePrivateKey,
                }),
            ),
            #[cfg(not(feature = "bls"))]
            Algorithm::BlsNormal | Algorithm::BlsSmall => Err(
                ParseError::UnsupportedImplementation(UnsupportedImplementation {
                    algorithm,
                    operation: CryptoOperation::ParsePrivateKey,
                }),
            ),
            #[cfg(not(feature = "gost"))]
            Algorithm::Gost3410_2012_256ParamSetA
            | Algorithm::Gost3410_2012_256ParamSetB
            | Algorithm::Gost3410_2012_256ParamSetC
            | Algorithm::Gost3410_2012_512ParamSetA
            | Algorithm::Gost3410_2012_512ParamSetB => Err(ParseError::UnsupportedImplementation(
                UnsupportedImplementation {
                    algorithm,
                    operation: CryptoOperation::ParsePrivateKey,
                },
            )),
            #[cfg(not(feature = "sm"))]
            Algorithm::Sm2 => Err(ParseError::UnsupportedImplementation(
                UnsupportedImplementation {
                    algorithm,
                    operation: CryptoOperation::ParsePrivateKey,
                },
            )),
        }
        .map(Secret::new)
        .map(Box::new)
        .map(PrivateKey)
    }
    /// Construct [`PrivateKey`] from hex encoded string.
    /// A shorthand over [`PrivateKey::from_bytes`]
    ///
    /// # Errors
    ///
    /// - If the given payload is not hex encoded
    /// - If the given payload is not a valid private key
    pub fn from_hex(algorithm: Algorithm, payload: impl AsRef<str>) -> Result<Self, ParseError> {
        let pairs = raw_hex_pairs(payload.as_ref().as_bytes())?;
        let decode = |buffer: &mut [u8]| {
            multihash::decode_hex_pairs(pairs, buffer);
            Self::from_bytes(algorithm, buffer)
        };
        // A 64-byte buffer covers a standard SM2 envelope and the common raw scalars.
        if pairs.len() <= 64 {
            let mut buffer = Zeroizing::new([0; 64]);
            decode(&mut buffer[..pairs.len()])
        } else {
            decode(&mut Zeroizing::new(vec![0; pairs.len()])[..])
        }
    }
    /// Get the digital signature algorithm of the private key
    pub fn algorithm(&self) -> Algorithm {
        use crate::secrecy::ExposeSecret;
        match self.0.expose_secret() {
            PrivateKeyInner::Ed25519(_) => Algorithm::Ed25519,
            PrivateKeyInner::Secp256k1(_) => Algorithm::Secp256k1,
            #[cfg(feature = "pqc")]
            PrivateKeyInner::MlDsa(key) => key.parameters().algorithm(),
            #[cfg(feature = "pqc")]
            PrivateKeyInner::AigisSig2Sm3(_) => Algorithm::AigisSig2Sm3,
            #[cfg(feature = "gost")]
            PrivateKeyInner::Gost { algorithm, .. } => *algorithm,
            #[cfg(feature = "sm")]
            PrivateKeyInner::Sm2(_) => Algorithm::Sm2,
            #[cfg(feature = "bls")]
            PrivateKeyInner::BlsNormal(_) => Algorithm::BlsNormal,
            #[cfg(feature = "bls")]
            PrivateKeyInner::BlsSmall(_) => Algorithm::BlsSmall,
        }
    }
    /// Fallibly extract the private-key payload.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError`] if an algorithm-specific private-key envelope
    /// cannot be encoded.
    // SM2 payload encoding is fallible under `feature = "sm"`; keep one
    // feature-independent signature for callers that canonicalize private keys.
    #[allow(clippy::unnecessary_wraps)]
    pub fn try_payload(&self) -> Result<Vec<u8>, ParseError> {
        use crate::secrecy::ExposeSecret;
        let payload = match self.0.expose_secret() {
            PrivateKeyInner::Ed25519(key) => zeroizing_secret_bytes_to_vec(key.to_bytes()),
            PrivateKeyInner::Secp256k1(key) => zeroizing_secret_bytes_to_vec(key.to_bytes()),
            #[cfg(feature = "pqc")]
            PrivateKeyInner::MlDsa(key) => key.to_vec(),
            #[cfg(feature = "pqc")]
            PrivateKeyInner::AigisSig2Sm3(key) => key.seed.to_vec(),
            #[cfg(feature = "gost")]
            PrivateKeyInner::Gost { secret, .. } => secret.as_bytes().to_vec(),
            #[cfg(feature = "sm")]
            PrivateKeyInner::Sm2(key) => {
                let secret = Zeroizing::new(key.secret_bytes());
                sm::encode_sm2_private_key_payload(key.distid(), secret.as_slice())?
            }
            #[cfg(feature = "bls")]
            PrivateKeyInner::BlsNormal(key) => key.as_bytes().to_vec(),
            #[cfg(feature = "bls")]
            PrivateKeyInner::BlsSmall(key) => key.as_bytes().to_vec(),
        };
        Ok(payload)
    }
    /// Extracts the raw bytes from the private key, copying the payload.
    ///
    /// `into_bytes()` without copying is not provided because underlying crypto
    /// libraries do not provide move functionality.
    pub fn to_bytes(&self) -> (Algorithm, Vec<u8>) {
        self.try_to_bytes()
            .expect("validated private-key payload should export")
    }
    /// Fallibly extract the signature algorithm and raw private-key payload.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError`] if an algorithm-specific private-key envelope
    /// cannot be encoded.
    pub fn try_to_bytes(&self) -> Result<(Algorithm, Vec<u8>), ParseError> {
        Ok((self.algorithm(), self.try_payload()?))
    }
}
impl norito::json::JsonDeserialize for KeyPair {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        let mut map = norito::json::MapVisitor::new(parser)?;
        let mut public_key: Option<PublicKey> = None;
        let mut private_key: Option<ExposedPrivateKey> = None;
        while let Some(field) = map.next_key()? {
            match field.as_str() {
                "public_key" => {
                    if public_key.is_some() {
                        return Err(norito::json::MapVisitor::duplicate_field("public_key"));
                    }
                    public_key = Some(map.parse_value()?);
                }
                "private_key" => {
                    if private_key.is_some() {
                        return Err(norito::json::MapVisitor::duplicate_field("private_key"));
                    }
                    private_key = Some(map.parse_value()?);
                }
                _ => map.skip_value()?,
            }
        }
        map.finish()?;
        let public_key =
            public_key.ok_or_else(|| norito::json::MapVisitor::missing_field("public_key"))?;
        let exposed =
            private_key.ok_or_else(|| norito::json::MapVisitor::missing_field("private_key"))?;
        KeyPair::new(public_key, exposed.0.clone()).map_err(|err| match err {
            Error::UnsupportedImplementation(original) => {
                norito::json::Error::UnsupportedFeature(original.algorithm.as_static_str())
            }
            other => norito::json::Error::Message(other.to_string()),
        })
    }
}
impl norito::json::JsonSerialize for KeyPair {
    fn json_serialize(&self, out: &mut String) {
        use norito::json::{self, Value};
        let mut map = norito::json::Map::new();
        map.insert(
            "public_key".into(),
            json::to_value(&self.public_key).expect("serialize public key"),
        );
        map.insert(
            "private_key".into(),
            json::to_value(&self.private_key).expect("serialize private key"),
        );
        json::JsonSerialize::json_serialize(&Value::Object(map), out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        out.begin_container()?;
        let result = (|| -> Result<(), norito::json::BoundedJsonError> {
            // The legacy `Value::Object` path is a `BTreeMap`, so preserve its
            // lexicographic key order exactly.
            out.push_str("{\"private_key\":")?;
            norito::json::JsonSerialize::json_serialize_to(&self.private_key, out)?;
            out.push_str(",\"public_key\":")?;
            norito::json::JsonSerialize::json_serialize_to(&self.public_key, out)?;
            out.push('}')?;
            Ok(())
        })();
        out.end_container();
        result
    }
}
impl FromStr for PrivateKey {
    type Err = ParseError;
    fn from_str(key: &str) -> Result<Self, Self::Err> {
        multihash::with_private_key_str(key, Self::from_bytes)
    }
}
impl ZeroizeOnDrop for PrivateKeyInner {}
impl Drop for PrivateKeyInner {
    fn drop(&mut self) {
        fn assert_will_zeroize_on_drop(_value: &mut impl ZeroizeOnDrop) {
            // Each backend owns the zeroization of its private key material.
        }
        match self {
            PrivateKeyInner::Ed25519(key) => {
                assert_will_zeroize_on_drop(key);
            }
            PrivateKeyInner::Secp256k1(key) => {
                assert_will_zeroize_on_drop(key);
            }
            #[cfg(feature = "pqc")]
            PrivateKeyInner::AigisSig2Sm3(key) => assert_will_zeroize_on_drop(key),
            #[cfg(feature = "pqc")]
            PrivateKeyInner::MlDsa(key) => {
                assert_will_zeroize_on_drop(key);
            }
            #[cfg(feature = "gost")]
            PrivateKeyInner::Gost { secret, .. } => {
                assert_will_zeroize_on_drop(secret);
            }
            #[cfg(feature = "sm")]
            PrivateKeyInner::Sm2(key) => {
                assert_will_zeroize_on_drop(key);
            }
            #[cfg(feature = "bls")]
            PrivateKeyInner::BlsNormal(key) => {
                key.zeroize();
            }
            #[cfg(feature = "bls")]
            PrivateKeyInner::BlsSmall(key) => {
                key.zeroize();
            }
        }
    }
}
const PRIVATE_KEY_REDACTED: &str = "[REDACTED PrivateKey]";
impl core::fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        PRIVATE_KEY_REDACTED.fmt(f)
    }
}
impl core::fmt::Display for PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        PRIVATE_KEY_REDACTED.fmt(f)
    }
}
impl norito::json::JsonSerialize for PrivateKey {
    fn json_serialize(&self, out: &mut String) {
        let redacted = PRIVATE_KEY_REDACTED.to_string();
        norito::json::JsonSerialize::json_serialize(&redacted, out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        norito::json::write_json_string_to(PRIVATE_KEY_REDACTED, out)
    }
}
/// Explicit wrapper for formatting or serializing private-key material (for example, in kagami).
///
/// [`FromStr`] accepts both a bare multihash hex string and an algorithm-prefixed
/// variant such as `"ml-dsa:<multihash-hex>"`. The default [`fmt::Display`] formatting returns
/// the bare multihash hex. Multihash hex is canonical: varint bytes are lowercase hex
/// and payload bytes are uppercase hex; parsing rejects non-canonical casing and
/// `0x` prefixes.
///
/// [`Debug`] is always redacted so that embedding this type in another debug-formatted
/// value cannot disclose key material. [`fmt::Display`], JSON/Norito serialization, and the
/// named export methods expose the private key deliberately and must not be used in logs.
#[derive(Clone, Eq, PartialEq, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::ExposedPrivateKey")]
pub struct ExposedPrivateKey(pub PrivateKey);
impl FromStr for ExposedPrivateKey {
    type Err = ParseError;
    fn from_str(key: &str) -> Result<Self, Self::Err> {
        let private_key = key.parse()?;
        Ok(ExposedPrivateKey(private_key))
    }
}
impl ExposedPrivateKey {
    fn encode_text(&self, prefixed: bool) -> Result<String, ParseError> {
        #[cfg(feature = "sm")]
        {
            use crate::secrecy::ExposeSecret as _;
            let private = &self.0;
            if let PrivateKeyInner::Sm2(key) = private.0.expose_secret() {
                return key.encode_private_multihash(prefixed);
            }
        }
        let (algorithm, payload) = self.0.try_to_bytes()?;
        let payload = Zeroizing::new(payload);
        multihash::encode_private_key_parts(algorithm, prefixed, [payload.as_slice()])
    }

    fn malformed_private_key_marker(&self) -> String {
        format!("invalid-private-key:{}", self.0.algorithm().as_static_str())
    }
    /// Format as a canonical bare private-key multihash hex string.
    ///
    /// For SM2 the encoder borrows the identifier and private scalar and
    /// writes them directly into the returned string.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError`] if the private-key payload cannot be encoded as a
    /// canonical multihash string.
    pub fn try_to_multihash_string(&self) -> Result<String, ParseError> {
        self.encode_text(false)
    }
    fn normalize(&self) -> String {
        self.try_to_multihash_string()
            .unwrap_or_else(|_| self.malformed_private_key_marker())
    }
    /// Fallibly format as an algorithm-prefixed multihash string (e.g., "ml-dsa:...").
    ///
    /// # Errors
    ///
    /// Returns [`ParseError`] if the private-key payload cannot be encoded as a
    /// canonical multihash string.
    pub fn try_to_prefixed_string(&self) -> Result<String, ParseError> {
        self.encode_text(true)
    }
    /// Format as an algorithm-prefixed multihash string (e.g., "ml-dsa:...").
    pub fn to_prefixed_string(&self) -> String {
        self.try_to_prefixed_string()
            .unwrap_or_else(|_| self.malformed_private_key_marker())
    }
}
impl fmt::Debug for ExposedPrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExposedPrivateKey")
            .field("algorithm", &self.0.algorithm())
            .field("private_key", &self.0)
            .finish()
    }
}
impl norito::json::JsonSerialize for ExposedPrivateKey {
    fn json_serialize(&self, out: &mut String) {
        let normalized = self.normalize();
        norito::json::JsonSerialize::json_serialize(&normalized, out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        norito::json::write_json_string_to(&self.normalize(), out)
    }
}
impl norito::json::JsonDeserialize for ExposedPrivateKey {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        let value: String = norito::json::JsonDeserialize::json_deserialize(parser)?;
        value
            .parse::<ExposedPrivateKey>()
            .map_err(ParseError::into_json_error)
    }
}

impl norito::core::SerializePayload for ExposedPrivateKey {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        let normalized = self.normalize();
        norito::core::SerializePayload::serialize(&normalized, writer)
    }
}

impl<'de> norito::core::DeserializePayload<'de> for ExposedPrivateKey {
    fn deserialize(archived: &'de norito::core::Archived<ExposedPrivateKey>) -> Self {
        Self::try_deserialize(archived).expect("ExposedPrivateKey normalization")
    }
    fn try_deserialize(
        archived: &'de norito::core::Archived<ExposedPrivateKey>,
    ) -> Result<Self, norito::core::Error> {
        let archived_str: &norito::core::Archived<String> = archived.cast();
        let raw = <String as norito::core::DeserializePayload>::try_deserialize(archived_str)?;
        raw.parse::<ExposedPrivateKey>()
            .map_err(ParseError::into_decode_error)
    }
}
impl fmt::Display for ExposedPrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.normalize())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct ZeroizingConstVec(ConstVec<u8>);
impl ZeroizingConstVec {
    fn new(bytes: Vec<u8>) -> Self {
        Self(ConstVec::from(bytes))
    }
    fn as_slice(&self) -> &[u8] {
        self.0.as_ref()
    }
}
impl Zeroize for ZeroizingConstVec {
    fn zeroize(&mut self) {
        let mut bytes = core::mem::take(&mut self.0).into_vec();
        let len = bytes.len();
        bytes.zeroize();
        bytes.resize(len, 0);
        #[cfg(test)]
        record_session_key_zeroization(&bytes);
        self.0 = ConstVec::from(bytes);
    }
}
impl ZeroizeOnDrop for ZeroizingConstVec {}
impl Drop for ZeroizingConstVec {
    fn drop(&mut self) {
        self.zeroize();
    }
}
impl AsRef<[u8]> for ZeroizingConstVec {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}
// The buffer a dropped session key left behind, kept for this crate's own tests only: a
// shipped destructor of secret material takes no process-wide lock and makes no copy.
#[cfg(test)]
fn session_key_zeroization_log() -> &'static std::sync::Mutex<Vec<u8>> {
    use std::sync::{Mutex, OnceLock};
    static LOG: OnceLock<Mutex<Vec<u8>>> = OnceLock::new();
    LOG.get_or_init(|| Mutex::new(Vec::new()))
}
#[cfg(test)]
fn session_key_zeroization_guard() -> std::sync::MutexGuard<'static, Vec<u8>> {
    session_key_zeroization_log()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
#[cfg(test)]
fn record_session_key_zeroization(bytes: &[u8]) {
    let mut guard = session_key_zeroization_guard();
    guard.clear();
    guard.extend_from_slice(bytes);
}
#[cfg(test)]
fn last_zeroized_session_key() -> Vec<u8> {
    session_key_zeroization_guard().clone()
}
#[cfg(test)]
fn clear_last_zeroized_session_key() {
    session_key_zeroization_guard().clear();
}
/// A session key derived from a key exchange. Will usually be used for a symmetric encryption afterwards
pub struct SessionKey(ZeroizingConstVec);
impl SessionKey {
    /// Create a new [`SessionKey`] from raw key material.
    pub fn new(payload: Vec<u8>) -> Self {
        Self(ZeroizingConstVec::new(payload))
    }
    pub(crate) fn from_zeroizing_vec(mut payload: Zeroizing<Vec<u8>>) -> Self {
        Self::new(core::mem::take(&mut *payload))
    }
    /// Expose the raw bytes of the session key
    pub fn payload(&self) -> &[u8] {
        self.0.as_ref()
    }
}
impl From<Vec<u8>> for SessionKey {
    fn from(payload: Vec<u8>) -> Self {
        Self::new(payload)
    }
}
/// Decode optional 0x-prefixed raw payloads into one exactly sized buffer.
pub(crate) fn hex_decode<T: AsRef<[u8]> + ?Sized>(payload: &T) -> Result<Vec<u8>, ParseError> {
    let pairs = raw_hex_pairs(payload.as_ref())?;
    let mut bytes = vec![0; pairs.len()];
    multihash::decode_hex_pairs(pairs, &mut bytes);
    Ok(bytes)
}

fn raw_hex_pairs(bytes: &[u8]) -> Result<&[[u8; 2]], ParseError> {
    let digits = match bytes {
        [b'0', b'x' | b'X', digits @ ..] => digits,
        _ => bytes,
    };
    multihash::checked_hex_pairs(digits).map_err(|err| ParseError::Invalid(err.to_string()))
}
pub mod error {
    //! Module containing errors
    use super::*;
    /// Error indicating algorithm could not be found
    #[derive(Debug, Clone, Copy)]
    pub struct NoSuchAlgorithm;
    impl fmt::Display for NoSuchAlgorithm {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("Algorithm not supported")
        }
    }
    impl std::error::Error for NoSuchAlgorithm {}
    /// Error parsing a key
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum ParseError {
        /// The supplied key encoding is malformed.
        Invalid(String),
        /// Its canonical identity is known but a local implementation is absent.
        UnsupportedImplementation(UnsupportedImplementation),
    }
    impl fmt::Display for ParseError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Invalid(message) => fmt::Display::fmt(message, f),
                Self::UnsupportedImplementation(original) => fmt::Display::fmt(original, f),
            }
        }
    }
    impl ParseError {
        pub(crate) fn into_decode_error(self) -> norito::Error {
            match self {
                Self::UnsupportedImplementation(original) => {
                    norito::Error::UnsupportedFeature(original.algorithm.as_static_str())
                }
                Self::Invalid(message) => norito::Error::Message(message),
            }
        }
        pub(crate) fn into_json_error(self) -> norito::json::Error {
            norito::json::Error::from_decode_resource(self.into_decode_error())
        }
    }
    impl std::error::Error for ParseError {}
    /// Error when dealing with cryptographic functions
    #[derive(Debug, PartialEq, Eq)]
    pub enum Error {
        /// The known algorithm lacks this local operation's implementation.
        UnsupportedImplementation(UnsupportedImplementation),
        /// A raw ML-DSA suite without an Iroha account algorithm lacks a local verifier.
        UnsupportedMlDsaSuite(MlDsaSuite),
        /// Returned when trying to create an algorithm which does not exist
        NoSuchAlgorithm(String),
        /// Occurs during deserialization of a private or public key
        Parse(ParseError),
        /// Returned when an error occurs during the signing process
        Signing(String),
        /// Returned when an error occurs during the signature verification process
        BadSignature,
        /// Local working memory for the operation could not be reserved. This is
        /// a fact about this node at this moment, not about the input: nothing
        /// was verified or refused, and a caller defers instead of rejecting.
        LocalAllocation,
        /// Returned when an error occurs during key generation
        KeyGen(String),
        /// A General purpose error message that doesn't fit in any category
        Other(String),
    }
    impl fmt::Display for Error {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::UnsupportedImplementation(original) => fmt::Display::fmt(original, f),
                Self::UnsupportedMlDsaSuite(suite) => {
                    write!(
                        f,
                        "signature verification implementation unavailable for {suite:?}"
                    )
                }
                Self::NoSuchAlgorithm(algorithm) => {
                    write!(f, "Algorithm '{algorithm}' is not supported")
                }
                Self::Parse(error) => write!(f, "Key could not be parsed. {error}"),
                Self::Signing(message) => write!(f, "Signing failed. {message}"),
                Self::BadSignature => f.write_str("Signature verification failed"),
                Self::LocalAllocation => {
                    f.write_str("Local working memory for the operation could not be reserved")
                }
                Self::KeyGen(message) => write!(f, "Key generation failed. {message}"),
                Self::Other(message) => write!(f, "General error. {message}"),
            }
        }
    }
    impl From<NoSuchAlgorithm> for Error {
        fn from(source: NoSuchAlgorithm) -> Self {
            Self::NoSuchAlgorithm(source.to_string())
        }
    }
    impl From<ParseError> for Error {
        fn from(source: ParseError) -> Self {
            match source {
                ParseError::UnsupportedImplementation(original) => {
                    Self::UnsupportedImplementation(original)
                }
                invalid => Self::Parse(invalid),
            }
        }
    }
    impl std::error::Error for Error {}
}
include!("lib_tests.rs");

#[cfg(test)]
mod bounded_key_encode_tests;

#[cfg(test)]
mod wrapper_traits_tests;
