//! Helpers for the Norito Streaming control-plane handshake and key management.
//!
//! This module wraps the lower-level primitives provided by `norito::streaming::crypto`
//! so that runtime components can verify `KeyUpdate`/`ContentKeyUpdate` frames,
//! derive transport keys, and unwrap Group Content Keys (GCKs) while enforcing
//! the monotonic counter and suite invariants mandated by the spec.
use crate::{
    Algorithm, KeyPair, PrivateKey, PublicKey, SessionKey, Signature,
    kex::is_x25519_low_order_public_key,
};
use norito::{
    NoritoDeserialize, NoritoSerialize,
    core::DecodeFromSlice,
    streaming::{
        CapabilityFlags, CapabilityRole, ContentKeyUpdate, EncryptionSuite, FeedbackHintFrame,
        Hash, HpkeSuite, KeyUpdate, PrivacyBucketGranularity, ReceiverReport,
        TransportCapabilityResolution,
        crypto::{
            self as streaming_crypto, ContentKeyState, CryptoError as StreamingCryptoError,
            KeyUpdateState, TransportKeys,
        },
    },
};
use rand::rngs::SysError;
use rand::rngs::SysRng;
use rand_core::TryRng;
use sha3::{Digest, Sha3_256};
use soranet_pq::{
    MlKemError, MlKemSuite, decapsulate_mlkem, encapsulate_mlkem_from_os, validate_mlkem_key_pair,
};
use std::{cmp, convert::TryInto, fmt};
use thiserror::Error;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};
use zeroize::Zeroizing;
const SNAPSHOT_KEY_DOMAIN: &[u8] = b"iroha.streaming.snapshot-key";
const FEEDBACK_FP_SHIFT: u32 = 16;
const FEEDBACK_ALPHA_FP: u32 = 13_107;
const FEEDBACK_OFFSET_FP: u32 = 327;
const FEEDBACK_CEIL_BIAS: u32 = 0xFFFF;
const FEC_WINDOW_CHUNKS: u32 = 12;
const MAX_PARITY_CHUNKS: u8 = 6;
const MAX_LOSS_PERCENT_X100: u16 = 10_000;
const FEEDBACK_MAX_LOSS_Q16: u32 = 1u32 << FEEDBACK_FP_SHIFT;
const GROUP_CONTENT_KEY_LEN: usize = 32;
/// Default ML-KEM suite used for streaming key material when no explicit override is configured.
pub const STREAMING_DEFAULT_KEM_SUITE: MlKemSuite = MlKemSuite::DEFAULT;
fn mlkem_suite_to_id(suite: MlKemSuite) -> u8 {
    match suite {
        MlKemSuite::MlKem512 => 0,
        MlKemSuite::MlKem768 => 1,
        MlKemSuite::MlKem1024 => 2,
    }
}
fn mlkem_suite_from_id(id: u8) -> Option<MlKemSuite> {
    match id {
        0 => Some(MlKemSuite::MlKem512),
        1 => Some(MlKemSuite::MlKem768),
        2 => Some(MlKemSuite::MlKem1024),
        _ => None,
    }
}
/// Errors that can occur while processing streaming handshake frames.
#[derive(Debug, Error)]
pub enum HandshakeError {
    /// Underlying streaming crypto failure while deriving or verifying handshake state.
    #[error(transparent)]
    Crypto(#[from] StreamingCryptoError),
    /// Norito codec failure when encoding or decoding control-plane frames.
    #[error(transparent)]
    Codec(#[from] norito::Error),
    /// Signature attached to a `KeyUpdate` frame failed verification.
    #[error("signature verification failed")]
    BadSignature,
    /// The remote advertised a key algorithm that this session cannot validate.
    #[error("unsupported key algorithm {0:?}")]
    UnsupportedAlgorithm(Algorithm),
    /// Transport keys have not yet been negotiated via a `KeyUpdate` exchange.
    #[error("transport keys not negotiated yet")]
    MissingTransportKeys,
    /// A content-encryption suite has not yet been negotiated for this session.
    #[error("content-encryption suite not negotiated yet")]
    SuiteNotNegotiated,
    /// The wrapped key payload was shorter than the nonce length implied by the suite.
    #[error("wrapped key payload too short (expected nonce {expected}, found {found})")]
    MalformedWrappedKey {
        /// Required nonce length for the negotiated suite.
        expected: usize,
        /// Actual byte length of the wrapped GCK payload received from the peer.
        found: usize,
    },
    /// A plaintext or restored Group Content Key (GCK) had the wrong length.
    #[error("invalid group content key length (expected {expected}, found {found})")]
    InvalidGroupContentKeyLength {
        /// Required GCK byte length.
        expected: usize,
        /// Actual byte length provided by the caller or snapshot.
        found: usize,
    },
    /// The remote advertised an ephemeral public key of unexpected length.
    #[error("invalid ephemeral public key length (expected {expected}, found {found})")]
    InvalidEphemeralPublicKey {
        /// Expected byte length for the negotiated suite.
        expected: usize,
        /// Length observed in the frame.
        found: usize,
    },
    /// The remote X25519 ephemeral public key is low-order and would derive an all-zero secret.
    #[error("x25519 ephemeral public key is low-order")]
    InvalidX25519EphemeralPublicKey,
    /// The remote Kyber public key had the wrong length.
    #[error("kyber public key length mismatch (expected {expected}, found {found})")]
    InvalidKyberPublicKeyLength {
        /// Expected byte length for a Kyber public key.
        expected: usize,
        /// Actual byte length provided by the caller.
        found: usize,
    },
    /// The remote Kyber public key bytes could not be decoded.
    #[error("kyber public key bytes rejected")]
    InvalidKyberPublicKey,
    /// The configured Kyber secret key had the wrong length.
    #[error("kyber secret key length mismatch (expected {expected}, found {found})")]
    InvalidKyberSecretKeyLength {
        /// Expected byte length for a Kyber secret key.
        expected: usize,
        /// Actual byte length provided by the caller.
        found: usize,
    },
    /// The configured Kyber secret key bytes could not be decoded.
    #[error("kyber secret key bytes rejected")]
    InvalidKyberSecretKey,
    /// The configured Kyber public key and secret key do not form one key pair.
    #[error("kyber public key does not match local secret key")]
    KyberKeyPairMismatch,
    /// Kyber remote public key has not been configured for this session.
    #[error("kyber remote public key not configured")]
    MissingKyberRemotePublic,
    /// Kyber local secret key has not been configured for this session.
    #[error("kyber local secret key not configured")]
    MissingKyberLocalSecret,
    /// X25519 local ephemeral key has not been prepared for this session.
    #[error("x25519 local ephemeral key not configured")]
    MissingX25519LocalEphemeral,
    /// The Kyber fingerprint advertised in the suite mismatched the configured key.
    #[error("kyber suite fingerprint mismatch: expected {expected:?}, found {found:?}")]
    KyberFingerprintMismatch {
        /// Fingerprint derived from the configured Kyber public key.
        expected: Hash,
        /// Fingerprint claimed by the remote frame.
        found: Hash,
    },
    /// Failed to decode the Kyber ciphertext transmitted in `KeyUpdate`.
    #[error("kyber ciphertext rejected")]
    InvalidKyberCiphertext,
    /// Encountered an unsupported ML-KEM suite identifier while restoring state.
    #[error("unsupported ML-KEM suite id {0}")]
    UnsupportedKemSuite(u8),
    /// Attempted to restore session state into a mismatched endpoint role.
    #[error("session role mismatch: expected {expected:?}, found {found:?}")]
    RoleMismatch {
        /// Role carried by the existing session.
        expected: CapabilityRole,
        /// Role stored inside the snapshot being restored.
        found: CapabilityRole,
    },
    /// Persisted snapshot metadata was internally inconsistent.
    #[error("invalid streaming session snapshot: {0}")]
    InvalidSnapshot(&'static str),
    /// A transport capability resolution was internally inconsistent.
    #[error("invalid transport capability resolution: {0}")]
    InvalidTransportCapabilities(&'static str),
    /// A feedback frame belonged to a different stream than this session already accepted.
    #[error("feedback stream id mismatch (expected {expected:?}, found {found:?})")]
    FeedbackStreamMismatch {
        /// Stream identifier already bound to the feedback state.
        expected: Hash,
        /// Stream identifier carried by the rejected feedback frame.
        found: Hash,
    },
    /// Secure random generation failed while preparing local streaming material.
    #[error("secure random generation failed")]
    Randomness(#[source] SysError),
    /// Local streaming material was inert all-zero bytes after generation or explicit setup.
    #[error("{operation} material must not be all zero")]
    InertRandomMaterial {
        /// Operation that produced inert all-zero material.
        operation: &'static str,
    },
    /// Signing a local `KeyUpdate` frame failed.
    #[error("key update signing failed")]
    Signing(#[source] crate::Error),
}
const KYBER_FINGERPRINT_DOMAIN: &[u8] = b"nsc_kyber_pk";
/// Errors that can occur while preparing local streaming key material.
#[derive(Debug, Error)]
pub enum KeyMaterialError {
    /// Identity keys must use Ed25519 so `KeyUpdate` signatures are interoperable.
    #[error("identity key must use Ed25519, found {0:?}")]
    UnsupportedIdentityAlgorithm(Algorithm),
    /// The supplied Kyber public key had an unexpected length.
    #[error("kyber public key length mismatch (expected {expected}, found {found})")]
    InvalidKyberPublicKeyLength {
        /// Expected byte length for a Kyber public key.
        expected: usize,
        /// Actual byte length provided by the caller.
        found: usize,
    },
    /// Kyber public key bytes failed validation.
    #[error("kyber public key bytes rejected")]
    InvalidKyberPublicKey,
    /// The supplied Kyber secret key had an unexpected length.
    #[error("kyber secret key length mismatch (expected {expected}, found {found})")]
    InvalidKyberSecretKeyLength {
        /// Expected byte length for a Kyber secret key.
        expected: usize,
        /// Actual byte length provided by the caller.
        found: usize,
    },
    /// Kyber secret key bytes failed validation.
    #[error("kyber secret key bytes rejected")]
    InvalidKyberSecretKey,
    /// Kyber public and secret keys were individually valid but not paired.
    #[error("kyber public key does not match secret key")]
    KyberKeyPairMismatch,
    /// Wrapper for lower-level handshake errors surfaced while installing material.
    #[error(transparent)]
    Handshake(HandshakeError),
}
impl From<HandshakeError> for KeyMaterialError {
    fn from(err: HandshakeError) -> Self {
        match err {
            HandshakeError::InvalidKyberPublicKeyLength { expected, found } => {
                Self::InvalidKyberPublicKeyLength { expected, found }
            }
            HandshakeError::InvalidKyberPublicKey => Self::InvalidKyberPublicKey,
            HandshakeError::InvalidKyberSecretKeyLength { expected, found } => {
                Self::InvalidKyberSecretKeyLength { expected, found }
            }
            HandshakeError::InvalidKyberSecretKey => Self::InvalidKyberSecretKey,
            HandshakeError::KyberKeyPairMismatch => Self::KyberKeyPairMismatch,
            other => Self::Handshake(other),
        }
    }
}
fn key_material_error_from_mlkem(err: &MlKemError) -> KeyMaterialError {
    match err {
        MlKemError::KeyPairMismatch { .. } | MlKemError::KeyPairPublicHashMismatch { .. } => {
            KeyMaterialError::KyberKeyPairMismatch
        }
        MlKemError::BadEncoding { .. }
        | MlKemError::InertKeyMaterial { .. }
        | MlKemError::NonCanonicalEncoding { .. }
        | MlKemError::BackendFailure { .. }
        | MlKemError::RngExt(_) => KeyMaterialError::InvalidKyberSecretKey,
    }
}
fn handshake_error_from_mlkem(err: &MlKemError) -> HandshakeError {
    match err {
        MlKemError::KeyPairMismatch { .. } | MlKemError::KeyPairPublicHashMismatch { .. } => {
            HandshakeError::KyberKeyPairMismatch
        }
        MlKemError::BadEncoding { .. }
        | MlKemError::InertKeyMaterial { .. }
        | MlKemError::NonCanonicalEncoding { .. }
        | MlKemError::BackendFailure { .. }
        | MlKemError::RngExt(_) => HandshakeError::InvalidKyberSecretKey,
    }
}
/// Runtime-owned key material used to drive the control-plane handshake.
#[derive(Clone)]
pub struct StreamingKeyMaterial {
    identity: KeyPair,
    kyber_public: Option<Vec<u8>>,
    kyber_secret: Option<Zeroizing<Vec<u8>>>,
    kyber_fingerprint: Option<Hash>,
    kem_suite: MlKemSuite,
}
impl fmt::Debug for StreamingKeyMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `Zeroizing` prints its contents, so the secret key is replaced by a marker.
        let kyber_secret = self.kyber_secret.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("StreamingKeyMaterial")
            .field("identity", &self.identity)
            .field("kyber_public", &self.kyber_public)
            .field("kyber_secret", &kyber_secret)
            .field("kyber_fingerprint", &self.kyber_fingerprint)
            .field("kem_suite", &self.kem_suite)
            .finish()
    }
}
impl StreamingKeyMaterial {
    /// Construct a new key-material bundle from an identity key pair.
    ///
    /// # Errors
    ///
    /// Returns [`KeyMaterialError::UnsupportedIdentityAlgorithm`] when the provided keys are not
    /// Ed25519, which is required for signing `KeyUpdate` frames.
    pub fn new(identity: KeyPair) -> Result<Self, KeyMaterialError> {
        if identity.algorithm() != Algorithm::Ed25519 {
            return Err(KeyMaterialError::UnsupportedIdentityAlgorithm(
                identity.algorithm(),
            ));
        }
        Ok(Self {
            identity,
            kyber_public: None,
            kyber_secret: None,
            kyber_fingerprint: None,
            kem_suite: STREAMING_DEFAULT_KEM_SUITE,
        })
    }
    /// Return the configured Ed25519 identity key pair.
    pub fn identity(&self) -> &KeyPair {
        &self.identity
    }
    /// Record the Kyber key pair used for HPKE interactions.
    ///
    /// # Errors
    ///
    /// Returns length/validation-related [`KeyMaterialError`] variants when the byte slices do not
    /// describe valid Kyber keys.
    pub fn set_kyber_keys(
        &mut self,
        public_key: &[u8],
        secret_key: &[u8],
    ) -> Result<(), KeyMaterialError> {
        let expected_public = self.kem_suite.public_key_len();
        if public_key.len() != expected_public {
            return Err(KeyMaterialError::InvalidKyberPublicKeyLength {
                expected: expected_public,
                found: public_key.len(),
            });
        }
        self.kem_suite
            .validate_public_key(public_key)
            .map_err(|_| KeyMaterialError::InvalidKyberPublicKey)?;
        validate_kyber_public_not_all_zero(public_key)
            .map_err(|()| KeyMaterialError::InvalidKyberPublicKey)?;
        let expected_secret = self.kem_suite.secret_key_len();
        if secret_key.len() != expected_secret {
            return Err(KeyMaterialError::InvalidKyberSecretKeyLength {
                expected: expected_secret,
                found: secret_key.len(),
            });
        }
        self.kem_suite
            .validate_secret_key(secret_key)
            .map_err(|_| KeyMaterialError::InvalidKyberSecretKey)?;
        validate_kyber_secret_not_all_zero(secret_key)
            .map_err(|()| KeyMaterialError::InvalidKyberSecretKey)?;
        validate_mlkem_key_pair(self.kem_suite, public_key, secret_key)
            .map_err(|err| key_material_error_from_mlkem(&err))?;
        let fingerprint = fingerprint_kyber_public(public_key, self.kem_suite);
        self.kyber_fingerprint = Some(fingerprint);
        self.kyber_public = Some(public_key.to_vec());
        self.kyber_secret = Some(Zeroizing::new(secret_key.to_vec()));
        Ok(())
    }
    /// Return the configured Kyber public key bytes, if present.
    pub fn kyber_public(&self) -> Option<&[u8]> {
        self.kyber_public.as_deref()
    }
    /// Return the configured Kyber secret key bytes, if present.
    pub fn kyber_secret(&self) -> Option<&[u8]> {
        self.kyber_secret.as_ref().map(|secret| secret.as_slice())
    }
    /// Return the fingerprint associated with the configured Kyber public key.
    pub fn kyber_fingerprint(&self) -> Option<Hash> {
        self.kyber_fingerprint
    }
    /// Return the ML-KEM suite configured for streaming HPKE.
    #[must_use]
    pub fn kem_suite(&self) -> MlKemSuite {
        self.kem_suite
    }
    /// Override the ML-KEM suite used for streaming HPKE. Existing key material is cleared when
    /// the suite changes so callers must provide fresh public/secret bytes for the new profile.
    pub fn set_kem_suite(&mut self, suite: MlKemSuite) {
        if self.kem_suite != suite {
            self.kyber_public = None;
            self.kyber_secret = None;
            self.kyber_fingerprint = None;
        }
        self.kem_suite = suite;
    }
    /// Install local key material onto a [`StreamingSession`], enabling HPKE decapsulation.
    ///
    /// Sessions that do not require Kyber support can call this without previously configuring
    /// Kyber keys; the method becomes a no-op in that case.
    ///
    /// # Errors
    ///
    /// Returns [`KeyMaterialError::InvalidKyberSecretKeyLength`] or
    /// [`KeyMaterialError::InvalidKyberSecretKey`] if the stored Kyber secret key bytes are
    /// rejected by [`StreamingSession::set_kyber_local_secret`], and propagates other
    /// [`KeyMaterialError`] variants surfaced while installing the key.
    pub fn install_into_session(
        &self,
        session: &mut StreamingSession,
    ) -> Result<(), KeyMaterialError> {
        session.set_kem_suite(self.kem_suite);
        match (&self.kyber_public, &self.kyber_secret) {
            (Some(public), Some(secret)) => session
                .set_kyber_local_key_pair(public.as_slice(), secret.as_slice())
                .map_err(KeyMaterialError::from)?,
            (None, Some(secret)) => session
                .set_kyber_local_secret(secret.as_slice())
                .map_err(KeyMaterialError::from)?,
            _ => {}
        }
        Ok(())
    }
    /// Convenience wrapper around [`StreamingSession::build_key_update`] using the stored identity.
    ///
    /// # Errors
    ///
    /// Returns the same [`HandshakeError`] variants as [`StreamingSession::build_key_update`],
    /// including [`HandshakeError::UnsupportedAlgorithm`] if the identity key is not Ed25519.
    pub fn build_key_update(
        &self,
        session: &mut StreamingSession,
        session_id: Hash,
        suite: &EncryptionSuite,
        protocol_version: u16,
        key_counter: u64,
    ) -> Result<KeyUpdate, HandshakeError> {
        session.build_key_update(
            session_id,
            suite,
            protocol_version,
            key_counter,
            self.identity.private_key(),
        )
    }
    /// Derive the symmetric session key used to encrypt streaming snapshots.
    #[must_use]
    pub fn snapshot_session_key(&self) -> SessionKey {
        let (_, private_bytes) = self.identity.private_key().to_bytes();
        let private = Zeroizing::new(private_bytes);
        let mut hasher = Sha3_256::new();
        hasher.update(SNAPSHOT_KEY_DOMAIN);
        hasher.update(&*private);
        SessionKey::from_zeroizing_vec(Zeroizing::new(hasher.finalize().to_vec()))
    }
}
/// Compute the Kyber fingerprint advertised inside `EncryptionSuite::Kyber768XChaCha20Poly1305`.
///
/// # Errors
///
/// Returns length/validation [`KeyMaterialError`] variants if the provided bytes are not a valid
/// Kyber public key.
pub fn kyber_public_fingerprint(public_key: &[u8]) -> Result<Hash, KeyMaterialError> {
    kyber_public_fingerprint_with_suite(public_key, STREAMING_DEFAULT_KEM_SUITE)
}
/// Compute the Kyber fingerprint for the provided suite.
///
/// # Errors
///
/// Returns length/validation [`KeyMaterialError`] variants if the provided bytes are not a valid
/// Kyber public key for the requested suite.
pub fn kyber_public_fingerprint_with_suite(
    public_key: &[u8],
    suite: MlKemSuite,
) -> Result<Hash, KeyMaterialError> {
    let expected = suite.public_key_len();
    if public_key.len() != expected {
        return Err(KeyMaterialError::InvalidKyberPublicKeyLength {
            expected,
            found: public_key.len(),
        });
    }
    suite
        .validate_public_key(public_key)
        .map_err(|_| KeyMaterialError::InvalidKyberPublicKey)?;
    validate_kyber_public_not_all_zero(public_key)
        .map_err(|()| KeyMaterialError::InvalidKyberPublicKey)?;
    Ok(fingerprint_kyber_public(public_key, suite))
}
fn fingerprint_kyber_public(bytes: &[u8], _suite: MlKemSuite) -> Hash {
    let mut hasher = Sha3_256::new();
    hasher.update(KYBER_FINGERPRINT_DOMAIN);
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}
fn validate_kyber_public_not_all_zero(public_key: &[u8]) -> Result<(), ()> {
    if public_key.iter().all(|&byte| byte == 0) {
        return Err(());
    }
    Ok(())
}
fn validate_kyber_secret_not_all_zero(secret_key: &[u8]) -> Result<(), ()> {
    if secret_key.iter().all(|&byte| byte == 0) {
        return Err(());
    }
    Ok(())
}
#[derive(Clone)]
enum EphemeralState {
    X25519(X25519Ephemeral),
}
#[derive(Clone, Copy)]
enum EphemeralMechanism<'suite> {
    X25519,
    Kyber768 { fingerprint: &'suite Hash },
}
fn suite_ephemeral_mechanism(
    suite: &EncryptionSuite,
) -> Result<EphemeralMechanism<'_>, StreamingCryptoError> {
    if let EncryptionSuite::X25519ChaCha20Poly1305(_) = suite {
        Ok(EphemeralMechanism::X25519)
    } else if let EncryptionSuite::Kyber768XChaCha20Poly1305(fingerprint) = suite {
        Ok(EphemeralMechanism::Kyber768 { fingerprint })
    } else {
        Err(StreamingCryptoError::UnsupportedSuite)
    }
}
#[derive(Clone)]
struct X25519Ephemeral {
    secret: StaticSecret,
    public: [u8; 32],
}
type EphemeralSharedSecret = Zeroizing<[u8; 32]>;
type OutboundEphemeralMaterial = (Vec<u8>, Option<EphemeralSharedSecret>);
fn fill_random_streaming<R>(
    rng: &mut R,
    operation: &'static str,
    dest: &mut [u8],
) -> Result<(), HandshakeError>
where
    R: TryRng<Error = SysError>,
{
    rng.try_fill_bytes(dest)
        .map_err(HandshakeError::Randomness)?;
    if !dest.is_empty() && dest.iter().all(|&byte| byte == 0) {
        return Err(HandshakeError::InertRandomMaterial { operation });
    }
    Ok(())
}
fn random_gck_nonce_from_rng<R>(rng: &mut R, nonce_len: usize) -> Result<Vec<u8>, HandshakeError>
where
    R: TryRng<Error = SysError>,
{
    let mut nonce = vec![0u8; nonce_len];
    fill_random_streaming(rng, "GCK wrap nonce", &mut nonce)?;
    Ok(nonce)
}
impl X25519Ephemeral {
    fn new_random() -> Result<Self, HandshakeError> {
        Self::new_random_from_rng(&mut SysRng)
    }
    fn new_random_from_rng<R>(rng: &mut R) -> Result<Self, HandshakeError>
    where
        R: TryRng<Error = SysError>,
    {
        let mut secret_bytes = Zeroizing::new([0u8; 32]);
        fill_random_streaming(rng, "X25519 ephemeral secret", secret_bytes.as_mut())?;
        let secret = StaticSecret::from(*secret_bytes);
        Ok(Self::from_secret(secret))
    }
    fn from_secret(secret: StaticSecret) -> Self {
        let public = X25519PublicKey::from(&secret).to_bytes();
        Self { secret, public }
    }
    fn shared_secret(
        &self,
        peer: &X25519PublicKey,
    ) -> Result<EphemeralSharedSecret, HandshakeError> {
        let shared = self.secret.diffie_hellman(peer);
        let mut out = Zeroizing::new([0u8; 32]);
        out.copy_from_slice(shared.as_bytes());
        if out.iter().all(|byte| *byte == 0) {
            return Err(HandshakeError::InvalidX25519EphemeralPublicKey);
        }
        Ok(out)
    }
}
fn decode_x25519_ephemeral_public_key(bytes: [u8; 32]) -> Result<X25519PublicKey, HandshakeError> {
    let public_key = X25519PublicKey::from(bytes);
    if is_x25519_low_order_public_key(&public_key) {
        return Err(HandshakeError::InvalidX25519EphemeralPublicKey);
    }
    Ok(public_key)
}
/// In-memory state machine for a single NSC control-stream pairing.
#[derive(Clone)]
pub struct StreamingSession {
    role: CapabilityRole,
    session_id: Option<Hash>,
    key_state: KeyUpdateState,
    /// Tracks the latest content-key rotation accepted by this session.
    content_state: ContentKeyState,
    suite: Option<EncryptionSuite>,
    sts_root: Option<Zeroizing<[u8; 32]>>,
    transport_keys: Option<TransportKeys>,
    latest_gck: Option<Zeroizing<Vec<u8>>>,
    cadence: Option<SessionCadence>,
    transport_resolution: Option<TransportCapabilityResolution>,
    transport_capabilities_hash: Option<Hash>,
    negotiated_capabilities: Option<CapabilityFlags>,
    feedback: FeedbackState,
    local_ephemeral: Option<EphemeralState>,
    kyber_local_public: Option<Vec<u8>>,
    kyber_local_fingerprint: Option<Hash>,
    kyber_remote_public: Option<Vec<u8>>,
    kyber_remote_fingerprint: Option<Hash>,
    kyber_local_secret: Option<Zeroizing<Vec<u8>>>,
    kem_suite: MlKemSuite,
}
/// Persistable view of the resolved transport capabilities.
#[derive(
    Copy, Clone, Debug, NoritoSerialize, NoritoDeserialize, PartialEq, Eq, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_crypto::streaming::TransportCapabilityResolutionSnapshot")]
pub struct TransportCapabilityResolutionSnapshot {
    /// Selected HPKE suite.
    pub hpke_suite: HpkeSuite,
    /// Whether QUIC DATAGRAM delivery is enabled.
    pub use_datagram: bool,
    /// Maximum DATAGRAM payload in bytes.
    pub max_segment_datagram_size: u16,
    /// Negotiated feedback-hint cadence in milliseconds.
    pub fec_feedback_interval_ms: u16,
    /// Privacy bucket granularity advertised for telemetry.
    pub privacy_bucket_granularity: PrivacyBucketGranularity,
}
impl From<&TransportCapabilityResolution> for TransportCapabilityResolutionSnapshot {
    fn from(resolution: &TransportCapabilityResolution) -> Self {
        Self {
            hpke_suite: resolution.hpke_suite,
            use_datagram: resolution.use_datagram,
            max_segment_datagram_size: resolution.max_segment_datagram_size,
            fec_feedback_interval_ms: resolution.fec_feedback_interval_ms,
            privacy_bucket_granularity: resolution.privacy_bucket_granularity,
        }
    }
}
impl From<TransportCapabilityResolutionSnapshot> for TransportCapabilityResolution {
    fn from(snapshot: TransportCapabilityResolutionSnapshot) -> Self {
        Self {
            hpke_suite: snapshot.hpke_suite,
            use_datagram: snapshot.use_datagram,
            max_segment_datagram_size: snapshot.max_segment_datagram_size,
            fec_feedback_interval_ms: snapshot.fec_feedback_interval_ms,
            privacy_bucket_granularity: snapshot.privacy_bucket_granularity,
        }
    }
}
impl<'a> norito::core::DecodeFromSlice<'a> for TransportCapabilityResolutionSnapshot {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::Error> {
        norito::core::decode_field_canonical::<TransportCapabilityResolutionSnapshot>(bytes)
    }
}
/// Minimal persistence snapshot for resuming streaming sessions after restarts.
///
/// It carries the transport root and the group content key, so `Debug` prints neither.
#[derive(Clone, NoritoSerialize, NoritoDeserialize, PartialEq, Eq, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::streaming::StreamingSessionSnapshot")]
pub struct StreamingSessionSnapshot {
    /// Endpoint role associated with the session.
    pub role: CapabilityRole,
    /// Unique session identifier derived from the establishing handshake.
    pub session_id: Hash,
    /// Number of key updates that have been processed in this session.
    pub key_counter: u64,
    /// Encryption suite negotiated for the session.
    pub suite: EncryptionSuite,
    /// Identifier for the ML-KEM suite associated with the control-plane HPKE keys.
    pub kem_suite_id: u8,
    /// Root of the STS transcript for resumable authentication.
    pub sts_root: [u8; 32],
    /// Latest group content key blob staged for distribution.
    pub latest_gck: Option<Vec<u8>>,
    /// Identifier of the most recent content key issued to the peer.
    pub last_content_key_id: Option<u64>,
    /// Logical start instant for the latest content key distributed.
    pub last_content_key_valid_from: Option<u64>,
    /// Persisted cadence state for deterministic rekey scheduling.
    pub cadence: Option<SessionCadenceSnapshot>,
    /// Resolved transport capabilities negotiated with the peer.
    pub transport_capabilities: Option<TransportCapabilityResolutionSnapshot>,
    /// Capability feature flags advertised by the peer.
    pub negotiated_capabilities: Option<CapabilityFlags>,
    /// Remote Kyber public key bytes expected for the session (if negotiated).
    pub kyber_remote_public: Option<Vec<u8>>,
    /// Remote Kyber fingerprint used to validate suite claims.
    pub kyber_remote_fingerprint: Option<Hash>,
    /// Local Kyber public key bytes advertised by outbound updates, if installed.
    #[norito(default)]
    pub kyber_local_public: Option<Vec<u8>>,
    /// Local Kyber fingerprint used to validate outbound suite claims.
    #[norito(default)]
    pub kyber_local_fingerprint: Option<Hash>,
}
impl fmt::Debug for StreamingSessionSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamingSessionSnapshot")
            .field("role", &self.role)
            .field("session_id", &self.session_id)
            .field("key_counter", &self.key_counter)
            .field("suite", &self.suite)
            .field("kem_suite_id", &self.kem_suite_id)
            .field("latest_gck_set", &self.latest_gck.is_some())
            .field("last_content_key_id", &self.last_content_key_id)
            .field(
                "last_content_key_valid_from",
                &self.last_content_key_valid_from,
            )
            .field("cadence", &self.cadence)
            .field("transport_capabilities", &self.transport_capabilities)
            .field("negotiated_capabilities", &self.negotiated_capabilities)
            .field("kyber_remote_fingerprint", &self.kyber_remote_fingerprint)
            .field("kyber_local_fingerprint", &self.kyber_local_fingerprint)
            .finish_non_exhaustive()
    }
}
impl<'a> DecodeFromSlice<'a> for StreamingSessionSnapshot {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::Error> {
        norito::core::decode_field_canonical::<StreamingSessionSnapshot>(bytes)
    }
}
#[cfg(test)]
mod snapshot_tests {
    use super::*;
    #[test]
    fn streaming_session_snapshot_decode_roundtrip() {
        let snapshot = StreamingSessionSnapshot {
            role: CapabilityRole::Viewer,
            session_id: [0x11; 32],
            key_counter: 1,
            suite: EncryptionSuite::X25519ChaCha20Poly1305([0x22; 32]),
            kem_suite_id: mlkem_suite_to_id(STREAMING_DEFAULT_KEM_SUITE),
            sts_root: [0x33; 32],
            latest_gck: Some(vec![0x44, 0x45]),
            last_content_key_id: Some(7),
            last_content_key_valid_from: Some(8),
            cadence: None,
            transport_capabilities: None,
            negotiated_capabilities: None,
            kyber_remote_public: None,
            kyber_remote_fingerprint: None,
            kyber_local_public: None,
            kyber_local_fingerprint: None,
        };
        let bytes = norito::codec::encode_adaptive(&snapshot);
        let (decoded, used) =
            StreamingSessionSnapshot::decode_from_slice(&bytes).expect("decode snapshot");
        assert_eq!(used, bytes.len());
        assert_eq!(decoded, snapshot);
    }
    #[test]
    fn streaming_session_snapshot_debug_omits_the_retained_secrets() {
        let snapshot = StreamingSessionSnapshot {
            role: CapabilityRole::Viewer,
            session_id: [0x11; 32],
            key_counter: 1,
            suite: EncryptionSuite::X25519ChaCha20Poly1305([0x22; 32]),
            kem_suite_id: mlkem_suite_to_id(STREAMING_DEFAULT_KEM_SUITE),
            sts_root: [0xE3; 32],
            latest_gck: Some(vec![0xE4; 32]),
            last_content_key_id: Some(7),
            last_content_key_valid_from: Some(8),
            cadence: None,
            transport_capabilities: None,
            negotiated_capabilities: None,
            kyber_remote_public: None,
            kyber_remote_fingerprint: None,
            kyber_local_public: None,
            kyber_local_fingerprint: None,
        };
        let printed = format!("{snapshot:?}");
        assert!(!printed.contains("227"), "transport root: {printed}");
        assert!(!printed.contains("228"), "group content key: {printed}");
        assert!(printed.contains("latest_gck_set: true"));
    }
    #[test]
    fn streaming_session_snapshot_rejects_invalid_payload() {
        let err = StreamingSessionSnapshot::decode_from_slice(b"invalid payload")
            .expect_err("invalid snapshot should fail");
        assert!(matches!(
            err,
            norito::Error::LengthMismatch | norito::Error::DecodePanic { .. }
        ));
    }
}
/// Snapshot of feedback-processing state captured for telemetry/reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeedbackStateSnapshot {
    /// Latest parity decision derived from feedback frames.
    pub parity_chunks: u8,
    /// Total feedback hints processed.
    pub hints_received: u32,
    /// Total receiver reports processed.
    pub reports_received: u32,
    /// Current EWMA of the observed loss (Q16 fixed point).
    pub loss_ewma_q16: Option<u32>,
    /// Latest delivered sequence reported by the viewer.
    pub last_delivered_sequence: Option<u64>,
    /// Last parity value reported by the viewer.
    pub latest_parity_applied: Option<u8>,
    /// Last advertised FEC budget from the viewer.
    pub latest_fec_budget: Option<u8>,
    /// Most recent report interval suggested by the viewer.
    pub report_interval_ms: Option<u16>,
    /// Latest latency gradient observed (Q16 fixed point, signed).
    pub latency_gradient_q16: i32,
    /// Latest RTT observation reported by the viewer (milliseconds).
    pub observed_rtt_ms: u16,
}
#[derive(Clone, Debug, Default)]
struct FeedbackState {
    stream_id: Option<Hash>,
    hints_received: u32,
    reports_received: u32,
    loss_ewma_q16: Option<u32>,
    parity_chunks: u8,
    latest_parity: Option<u8>,
    latest_parity_applied: Option<u8>,
    latest_fec_budget: Option<u8>,
    last_delivered_sequence: Option<u64>,
    report_interval_ms: Option<u16>,
    latency_gradient_q16: i32,
    observed_rtt_ms: u16,
}
/// Persisted view of the session rekey cadence.
#[derive(
    Clone, Copy, Debug, NoritoSerialize, NoritoDeserialize, PartialEq, Eq, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_crypto::streaming::SessionCadenceSnapshot")]
pub struct SessionCadenceSnapshot {
    /// Wall-clock start of the session in milliseconds since Unix epoch.
    pub started_at_ms: u64,
    /// Total payload bytes transmitted since session start.
    pub total_payload_bytes: u64,
}
impl<'a> DecodeFromSlice<'a> for SessionCadenceSnapshot {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::Error> {
        norito::core::decode_field_canonical::<SessionCadenceSnapshot>(bytes)
    }
}
/// Deterministic cadence tracker used to decide when rekeys must be emitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionCadence {
    started_at_ms: u64,
    total_payload_bytes: u64,
}
impl SessionCadence {
    /// Maximum payload budget per HPKE key (64 MiB).
    pub const PAYLOAD_BUDGET_BYTES: u64 = 64 * 1024 * 1024;
    /// Maximum wall-clock budget per HPKE key (5 minutes).
    pub const DURATION_BUDGET_MS: u64 = 300_000;
    /// Construct a new cadence tracker starting at the given millisecond timestamp.
    #[must_use]
    pub const fn new(started_at_ms: u64) -> Self {
        Self {
            started_at_ms,
            total_payload_bytes: 0,
        }
    }
    /// Return the session start timestamp the cadence is anchored to.
    #[must_use]
    pub const fn started_at_ms(&self) -> u64 {
        self.started_at_ms
    }
    /// Return the cumulative payload bytes accounted for by this cadence.
    #[must_use]
    pub const fn total_payload_bytes(&self) -> u64 {
        self.total_payload_bytes
    }
    /// Record additional payload bytes emitted while using the current transport keys.
    pub fn record_payload_bytes(&mut self, bytes: u64) {
        self.total_payload_bytes = self.total_payload_bytes.saturating_add(bytes);
    }
    /// Overwrite the cumulative payload counter (e.g., after snapshot restoration).
    pub fn set_total_payload_bytes(&mut self, total: u64) {
        self.total_payload_bytes = total;
    }
    /// Compute the minimum `KeyUpdate.key_counter` required at `now_ms`.
    ///
    /// The counter grows whenever the cumulative payload crosses a 64 MiB boundary or the
    /// elapsed time since session start exceeds the 5-minute budget.
    #[must_use]
    pub fn required_key_counter(&self, now_ms: u64) -> u64 {
        let elapsed_ms = now_ms.saturating_sub(self.started_at_ms);
        let payload_rekeys = Self::div_ceil(self.total_payload_bytes, Self::PAYLOAD_BUDGET_BYTES);
        let time_rekeys = Self::div_ceil(elapsed_ms, Self::DURATION_BUDGET_MS);
        cmp::max(1, payload_rekeys.max(time_rekeys))
    }
    /// Produce a snapshot suitable for persistence.
    #[must_use]
    pub const fn snapshot(&self) -> SessionCadenceSnapshot {
        SessionCadenceSnapshot {
            started_at_ms: self.started_at_ms,
            total_payload_bytes: self.total_payload_bytes,
        }
    }
    /// Reconstruct a cadence tracker from a previously recorded snapshot.
    #[must_use]
    pub const fn from_snapshot(snapshot: SessionCadenceSnapshot) -> Self {
        Self {
            started_at_ms: snapshot.started_at_ms,
            total_payload_bytes: snapshot.total_payload_bytes,
        }
    }
    const fn div_ceil(value: u64, divisor: u64) -> u64 {
        debug_assert!(divisor > 0, "cadence divisor must be non-zero");
        if value == 0 {
            0
        } else {
            1 + (value - 1) / divisor
        }
    }
}
impl fmt::Debug for StreamingSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamingSession")
            .field("role", &self.role)
            .field("session_id", &self.session_id)
            .field("suite", &self.suite)
            .field("key_state", &self.key_state)
            .field("content_state", &self.content_state)
            .field("transport_keys", &self.transport_keys.is_some())
            .field("sts_root_set", &self.sts_root.is_some())
            .field("latest_gck_len", &self.latest_gck().map(<[u8]>::len))
            .field("cadence_set", &self.cadence.is_some())
            .field("transport_resolution", &self.transport_resolution)
            .field(
                "transport_capabilities_hash",
                &self.transport_capabilities_hash,
            )
            .field("negotiated_capabilities", &self.negotiated_capabilities)
            .field("feedback", &self.feedback)
            .field("local_ephemeral_set", &self.local_ephemeral.is_some())
            .field("kyber_local_public_set", &self.kyber_local_public.is_some())
            .field("kyber_local_fingerprint", &self.kyber_local_fingerprint)
            .field(
                "kyber_remote_public_set",
                &self.kyber_remote_public.is_some(),
            )
            .field("kyber_remote_fingerprint", &self.kyber_remote_fingerprint)
            .field("kyber_local_secret_set", &self.kyber_local_secret.is_some())
            .field("kem_suite", &self.kem_suite)
            .finish()
    }
}
impl StreamingSession {
    /// Create a new session state machine for the given endpoint role.
    pub fn new(role: CapabilityRole) -> Self {
        Self {
            role,
            session_id: None,
            key_state: KeyUpdateState::default(),
            content_state: ContentKeyState::default(),
            suite: None,
            sts_root: None,
            transport_keys: None,
            latest_gck: None,
            cadence: None,
            transport_resolution: None,
            transport_capabilities_hash: None,
            negotiated_capabilities: None,
            feedback: FeedbackState::default(),
            local_ephemeral: None,
            kyber_local_public: None,
            kyber_local_fingerprint: None,
            kyber_remote_public: None,
            kyber_remote_fingerprint: None,
            kyber_local_secret: None,
            kem_suite: STREAMING_DEFAULT_KEM_SUITE,
        }
    }
    /// Override the ML-KEM suite used when negotiating HPKE material for this session.
    pub fn set_kem_suite(&mut self, suite: MlKemSuite) {
        if self.kem_suite != suite {
            self.kyber_local_public = None;
            self.kyber_local_fingerprint = None;
            self.kyber_remote_public = None;
            self.kyber_remote_fingerprint = None;
            self.kyber_local_secret = None;
        }
        self.kem_suite = suite;
    }
    fn reset_for_new_session(&mut self) {
        self.session_id = None;
        self.key_state = KeyUpdateState::default();
        self.content_state = ContentKeyState::default();
        self.suite = None;
        self.sts_root = None;
        self.transport_keys = None;
        self.latest_gck = None;
        self.cadence = None;
        self.transport_resolution = None;
        self.transport_capabilities_hash = None;
        self.negotiated_capabilities = None;
        self.feedback = FeedbackState::default();
    }
    /// Return the endpoint role associated with this session.
    pub fn role(&self) -> CapabilityRole {
        self.role
    }
    /// Return the negotiated encryption suite, if one has been recorded.
    pub fn negotiated_suite(&self) -> Option<&EncryptionSuite> {
        self.suite.as_ref()
    }
    /// Return the derived transport keys, if the handshake has completed.
    pub fn transport_keys(&self) -> Option<&TransportKeys> {
        self.transport_keys.as_ref()
    }
    /// Return the negotiated transport capability resolution, if recorded.
    pub fn transport_capabilities(&self) -> Option<&TransportCapabilityResolution> {
        self.transport_resolution.as_ref()
    }
    /// Return the hash of the negotiated transport capabilities.
    pub fn transport_capabilities_hash(&self) -> Option<Hash> {
        self.transport_capabilities_hash
    }
    /// Return the negotiated feature flags for this session, if any.
    pub fn capabilities(&self) -> Option<CapabilityFlags> {
        self.negotiated_capabilities
    }
    /// Record the resolved transport capability negotiation.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::InvalidTransportCapabilities`] when the supplied resolution does
    /// not match the negotiated DATAGRAM/fallback transport shape.
    pub fn record_transport_capabilities(
        &mut self,
        resolution: TransportCapabilityResolution,
    ) -> Result<(), HandshakeError> {
        Self::validate_transport_capabilities(resolution)?;
        self.transport_capabilities_hash = Some(resolution.capabilities_hash());
        self.transport_resolution = Some(resolution);
        Ok(())
    }
    /// Record the accepted capability feature flags.
    pub fn record_capabilities(&mut self, capabilities: CapabilityFlags) {
        self.negotiated_capabilities = Some(capabilities);
    }
    /// Return the Session Transport Secret (STS) root derived from the last key update.
    pub fn sts_root(&self) -> Option<&[u8; 32]> {
        self.sts_root.as_deref()
    }
    /// Return the most recently unwrapped Group Content Key (GCK), if available.
    pub fn latest_gck(&self) -> Option<&[u8]> {
        self.latest_gck.as_deref().map(Vec::as_slice)
    }
    /// Record a feedback hint and update EWMA/loss state.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::FeedbackStreamMismatch`] when the hint stream identifier differs
    /// from the first feedback frame accepted for this session.
    pub fn process_feedback_hint(
        &mut self,
        hint: &FeedbackHintFrame,
    ) -> Result<(), HandshakeError> {
        let feedback = &mut self.feedback;
        feedback.record_stream_id(hint.stream_id)?;
        let loss_sample = clamp_feedback_loss_q16(hint.loss_ewma_q16);
        feedback.hints_received = feedback.hints_received.saturating_add(1);
        feedback.report_interval_ms = Some(hint.report_interval_ms);
        feedback.parity_chunks = feedback
            .parity_chunks
            .max(hint.parity_chunks.min(MAX_PARITY_CHUNKS));
        feedback.latency_gradient_q16 = hint.latency_gradient_q16;
        feedback.observed_rtt_ms = hint.observed_rtt_ms;
        feedback.loss_ewma_q16 = Some(
            feedback
                .loss_ewma_q16
                .map_or(loss_sample, |current| ewma_update(current, loss_sample)),
        );
        Ok(())
    }
    /// Record a receiver report and return the parity decision for the current window.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::FeedbackStreamMismatch`] when the report stream identifier differs
    /// from the first feedback frame accepted for this session.
    pub fn process_receiver_report(
        &mut self,
        report: &ReceiverReport,
    ) -> Result<u8, HandshakeError> {
        let feedback = &mut self.feedback;
        feedback.record_stream_id(report.stream_id)?;
        feedback.reports_received = feedback.reports_received.saturating_add(1);
        feedback.last_delivered_sequence = Some(report.delivered_sequence);
        feedback.latest_parity_applied = Some(report.parity_applied.min(MAX_PARITY_CHUNKS));
        feedback.latest_fec_budget = Some(report.fec_budget.min(MAX_PARITY_CHUNKS));
        let loss_fp = feedback
            .loss_ewma_q16
            .or_else(|| loss_percent_to_q16(report.loss_percent_x100))
            .unwrap_or(0);
        let mut parity = parity_from_loss_fp(loss_fp);
        if let Some(existing) = feedback.latest_parity {
            parity = parity.max(existing);
        }
        parity = parity.min(MAX_PARITY_CHUNKS);
        feedback.latest_parity = Some(parity);
        feedback.parity_chunks = feedback.parity_chunks.max(parity);
        Ok(parity)
    }
    /// Return the latest parity derived from feedback state.
    pub fn latest_feedback_parity(&self) -> Option<u8> {
        self.feedback.latest_parity
    }
    /// Produce a snapshot of the feedback state for persistence/telemetry.
    pub fn feedback_snapshot(&self) -> Option<FeedbackStateSnapshot> {
        if self.feedback.hints_received == 0
            && self.feedback.reports_received == 0
            && self.feedback.latest_parity.is_none()
        {
            None
        } else {
            Some(self.feedback.snapshot())
        }
    }
    /// Return the cadence tracker associated with this session, if one is installed.
    pub fn cadence(&self) -> Option<&SessionCadence> {
        self.cadence.as_ref()
    }
    /// Return a mutable reference to the cadence tracker, if one is installed.
    pub fn cadence_mut(&mut self) -> Option<&mut SessionCadence> {
        self.cadence.as_mut()
    }
    /// Replace the cadence tracker for this session.
    pub fn set_cadence(&mut self, cadence: SessionCadence) {
        self.cadence = Some(cadence);
    }
    /// Capture the current handshake state so it can be persisted and restored later.
    pub fn snapshot_state(&self) -> Option<StreamingSessionSnapshot> {
        let session_id = self.session_id?;
        let key_counter = self.key_state.last_counter()?;
        let suite = self.suite.or_else(|| self.key_state.suite().copied())?;
        let sts_root = *self.sts_root()?;
        Some(StreamingSessionSnapshot {
            role: self.role,
            session_id,
            key_counter,
            suite,
            kem_suite_id: mlkem_suite_to_id(self.kem_suite),
            sts_root,
            latest_gck: self.latest_gck().map(<[u8]>::to_vec),
            last_content_key_id: self.content_state.last_id(),
            last_content_key_valid_from: self.content_state.last_valid_from(),
            cadence: self.cadence.as_ref().map(SessionCadence::snapshot),
            transport_capabilities: self
                .transport_resolution
                .as_ref()
                .map(TransportCapabilityResolutionSnapshot::from),
            negotiated_capabilities: self.negotiated_capabilities,
            kyber_remote_public: self.kyber_remote_public.clone(),
            kyber_remote_fingerprint: self.kyber_remote_fingerprint,
            kyber_local_public: self.kyber_local_public.clone(),
            kyber_local_fingerprint: self.kyber_local_fingerprint,
        })
    }
    /// Restore a previously snapshotted handshake state, replacing the current context.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::RoleMismatch`] when the snapshot was captured for the opposite
    /// endpoint role, or [`HandshakeError::Crypto`] if the stored transport root cannot be used
    /// to re-derive the symmetric keys.
    pub fn restore_from_snapshot(
        &mut self,
        snapshot: StreamingSessionSnapshot,
    ) -> Result<(), HandshakeError> {
        let StreamingSessionSnapshot {
            role,
            session_id,
            key_counter,
            suite,
            kem_suite_id,
            sts_root,
            latest_gck,
            last_content_key_id,
            last_content_key_valid_from,
            cadence,
            transport_capabilities: transport_capabilities_snapshot,
            negotiated_capabilities: negotiated_capabilities_snapshot,
            kyber_remote_public,
            kyber_remote_fingerprint,
            kyber_local_public,
            kyber_local_fingerprint,
        } = snapshot;
        if role != self.role {
            return Err(HandshakeError::RoleMismatch {
                expected: self.role,
                found: role,
            });
        }
        Self::validate_snapshot_key_counter(key_counter)?;
        Self::validate_snapshot_content_key_fields(
            latest_gck.as_deref(),
            last_content_key_id,
            last_content_key_valid_from,
        )?;
        let restored_kem_suite = mlkem_suite_from_id(kem_suite_id)
            .ok_or(HandshakeError::UnsupportedKemSuite(kem_suite_id))?;
        let restored_kyber_remote = Self::validate_snapshot_kyber_remote_fields(
            restored_kem_suite,
            kyber_remote_public,
            kyber_remote_fingerprint,
        )?;
        let restored_kyber_local = Self::validate_snapshot_kyber_local_fields(
            restored_kem_suite,
            kyber_local_public,
            kyber_local_fingerprint,
        )?;
        Self::validate_snapshot_kyber_local_secret_binding(
            restored_kem_suite,
            restored_kyber_local.as_ref(),
            self.kyber_local_secret.as_ref(),
        )?;
        Self::validate_snapshot_suite_kem_binding(
            &suite,
            restored_kem_suite,
            restored_kyber_remote
                .as_ref()
                .map(|(_, fingerprint)| *fingerprint),
            restored_kyber_local
                .as_ref()
                .map(|(_, fingerprint)| *fingerprint),
        )?;
        let (restored_kyber_remote_public, restored_kyber_remote_fingerprint) =
            match restored_kyber_remote {
                Some((public, fingerprint)) => (Some(public), Some(fingerprint)),
                None => (None, None),
            };
        let (restored_kyber_local_public, restored_kyber_local_fingerprint) =
            match restored_kyber_local {
                Some((public, fingerprint)) => (Some(public), Some(fingerprint)),
                None => (None, None),
            };
        let transport =
            streaming_crypto::derive_transport_keys_from_sts_root(&sts_root, self.role)?;
        let transport_resolution =
            Self::validate_snapshot_transport_capabilities(transport_capabilities_snapshot)?;
        let transport_capabilities_hash = transport_resolution
            .as_ref()
            .map(TransportCapabilityResolution::capabilities_hash);
        self.reset_for_new_session();
        self.session_id = Some(session_id);
        self.key_state.restore(Some(key_counter), Some(suite))?;
        self.suite = Some(suite);
        self.kem_suite = restored_kem_suite;
        self.sts_root = Some(Zeroizing::new(sts_root));
        self.transport_keys = Some(transport);
        self.latest_gck = latest_gck.map(Zeroizing::new);
        self.content_state
            .restore(last_content_key_id, last_content_key_valid_from)?;
        self.cadence = cadence.map(SessionCadence::from_snapshot);
        self.transport_capabilities_hash = transport_capabilities_hash;
        self.transport_resolution = transport_resolution;
        self.negotiated_capabilities = negotiated_capabilities_snapshot;
        self.kyber_remote_public = restored_kyber_remote_public;
        self.kyber_remote_fingerprint = restored_kyber_remote_fingerprint;
        self.kyber_local_public = restored_kyber_local_public;
        self.kyber_local_fingerprint = restored_kyber_local_fingerprint;
        Ok(())
    }
    fn validate_snapshot_key_counter(key_counter: u64) -> Result<(), HandshakeError> {
        if key_counter == 0 {
            return Err(HandshakeError::InvalidSnapshot(
                "key counter must be nonzero",
            ));
        }
        Ok(())
    }
    fn validate_snapshot_content_key_fields(
        latest_gck: Option<&[u8]>,
        last_content_key_id: Option<u64>,
        last_content_key_valid_from: Option<u64>,
    ) -> Result<(), HandshakeError> {
        let has_latest_gck = latest_gck.is_some();
        let has_content_key_id = last_content_key_id.is_some();
        let has_valid_from = last_content_key_valid_from.is_some();
        if has_latest_gck == has_content_key_id && has_content_key_id == has_valid_from {
            if let Some(gck) = latest_gck {
                Self::validate_group_content_key_len(gck)?;
            }
            return Ok(());
        }
        Err(HandshakeError::InvalidSnapshot(
            "content key metadata must be all present or all absent",
        ))
    }
    fn validate_snapshot_transport_capabilities(
        snapshot: Option<TransportCapabilityResolutionSnapshot>,
    ) -> Result<Option<TransportCapabilityResolution>, HandshakeError> {
        let Some(snapshot) = snapshot else {
            return Ok(None);
        };
        let resolution = TransportCapabilityResolution::from(snapshot);
        Self::validate_transport_capability_shape(
            resolution,
            "datagram transport snapshot requires nonzero datagram size",
            "stream transport snapshot must not carry datagram size",
        )
        .map_err(HandshakeError::InvalidSnapshot)?;
        Ok(Some(resolution))
    }
    fn validate_transport_capabilities(
        resolution: TransportCapabilityResolution,
    ) -> Result<(), HandshakeError> {
        Self::validate_transport_capability_shape(
            resolution,
            "datagram transport resolution requires nonzero datagram size",
            "stream transport resolution must not carry datagram size",
        )
        .map_err(HandshakeError::InvalidTransportCapabilities)
    }
    fn validate_transport_capability_shape(
        resolution: TransportCapabilityResolution,
        datagram_without_size: &'static str,
        stream_with_size: &'static str,
    ) -> Result<(), &'static str> {
        if resolution.use_datagram {
            if resolution.max_segment_datagram_size == 0 {
                return Err(datagram_without_size);
            }
        } else if resolution.max_segment_datagram_size != 0 {
            return Err(stream_with_size);
        }
        Ok(())
    }
    fn validate_group_content_key_len(gck: &[u8]) -> Result<(), HandshakeError> {
        if gck.len() != GROUP_CONTENT_KEY_LEN {
            return Err(HandshakeError::InvalidGroupContentKeyLength {
                expected: GROUP_CONTENT_KEY_LEN,
                found: gck.len(),
            });
        }
        Ok(())
    }
    fn validate_snapshot_kyber_remote_fields(
        kem_suite: MlKemSuite,
        kyber_remote_public: Option<Vec<u8>>,
        kyber_remote_fingerprint: Option<Hash>,
    ) -> Result<Option<(Vec<u8>, Hash)>, HandshakeError> {
        Self::validate_snapshot_kyber_key_fields(
            kem_suite,
            kyber_remote_public,
            kyber_remote_fingerprint,
            "kyber remote metadata must be all present or all absent",
        )
    }
    fn validate_snapshot_kyber_local_fields(
        kem_suite: MlKemSuite,
        kyber_local_public: Option<Vec<u8>>,
        kyber_local_fingerprint: Option<Hash>,
    ) -> Result<Option<(Vec<u8>, Hash)>, HandshakeError> {
        Self::validate_snapshot_kyber_key_fields(
            kem_suite,
            kyber_local_public,
            kyber_local_fingerprint,
            "kyber local metadata must be all present or all absent",
        )
    }
    fn validate_snapshot_kyber_key_fields(
        kem_suite: MlKemSuite,
        kyber_public: Option<Vec<u8>>,
        kyber_fingerprint: Option<Hash>,
        partial_error: &'static str,
    ) -> Result<Option<(Vec<u8>, Hash)>, HandshakeError> {
        match (kyber_public, kyber_fingerprint) {
            (None, None) => Ok(None),
            (Some(public_key), Some(expected_fingerprint)) => {
                let expected_len = kem_suite.public_key_len();
                if public_key.len() != expected_len {
                    return Err(HandshakeError::InvalidKyberPublicKeyLength {
                        expected: expected_len,
                        found: public_key.len(),
                    });
                }
                kem_suite
                    .validate_public_key(public_key.as_slice())
                    .map_err(|_| HandshakeError::InvalidKyberPublicKey)?;
                validate_kyber_public_not_all_zero(public_key.as_slice())
                    .map_err(|()| HandshakeError::InvalidKyberPublicKey)?;
                let fingerprint = fingerprint_kyber_public(public_key.as_slice(), kem_suite);
                if fingerprint != expected_fingerprint {
                    return Err(HandshakeError::KyberFingerprintMismatch {
                        expected: expected_fingerprint,
                        found: fingerprint,
                    });
                }
                Ok(Some((public_key, fingerprint)))
            }
            _ => Err(HandshakeError::InvalidSnapshot(partial_error)),
        }
    }
    fn validate_snapshot_kyber_local_secret_binding(
        kem_suite: MlKemSuite,
        kyber_local: Option<&(Vec<u8>, Hash)>,
        local_secret: Option<&Zeroizing<Vec<u8>>>,
    ) -> Result<(), HandshakeError> {
        let Some((public_key, _fingerprint)) = kyber_local else {
            return Ok(());
        };
        let secret_key = local_secret.ok_or(HandshakeError::MissingKyberLocalSecret)?;
        validate_mlkem_key_pair(kem_suite, public_key.as_slice(), secret_key.as_slice())
            .map_err(|err| handshake_error_from_mlkem(&err))?;
        Ok(())
    }
    fn validate_snapshot_suite_kem_binding(
        suite: &EncryptionSuite,
        kem_suite: MlKemSuite,
        kyber_remote_fingerprint: Option<Hash>,
        kyber_local_fingerprint: Option<Hash>,
    ) -> Result<(), HandshakeError> {
        if let EncryptionSuite::Kyber768XChaCha20Poly1305(suite_fingerprint) = suite {
            if kem_suite != MlKemSuite::MlKem768 {
                return Err(HandshakeError::InvalidSnapshot(
                    "kyber768 suite requires mlkem768 snapshot metadata",
                ));
            }
            let matches_remote = kyber_remote_fingerprint == Some(*suite_fingerprint);
            let matches_local = kyber_local_fingerprint == Some(*suite_fingerprint);
            if !matches_remote && !matches_local {
                let found = kyber_remote_fingerprint.or(kyber_local_fingerprint).ok_or(
                    HandshakeError::InvalidSnapshot(
                        "kyber suite requires kyber local or remote metadata",
                    ),
                )?;
                return Err(HandshakeError::KyberFingerprintMismatch {
                    expected: *suite_fingerprint,
                    found,
                });
            }
        }
        Ok(())
    }
    /// Return the local ephemeral public key for the negotiated suite, generating it if needed.
    ///
    /// For Kyber suites this returns the encapsulation ciphertext only. It does not install
    /// transport keys or negotiated-suite state; callers must use
    /// [`StreamingSession::build_key_update`] or [`StreamingSession::process_remote_key_update`] to
    /// commit a signed key-update exchange.
    ///
    /// # Errors
    ///
    /// Returns an error when the requested encryption suite does not define an ephemeral key type
    /// supported by this implementation.
    pub fn local_ephemeral_public(
        &mut self,
        suite: &EncryptionSuite,
    ) -> Result<Vec<u8>, HandshakeError> {
        let (public, _shared_secret) = self.outbound_ephemeral_material(suite)?;
        Ok(public)
    }
    fn outbound_ephemeral_material(
        &mut self,
        suite: &EncryptionSuite,
    ) -> Result<OutboundEphemeralMaterial, HandshakeError> {
        match suite_ephemeral_mechanism(suite)? {
            EphemeralMechanism::X25519 => {
                let eph = self.ensure_x25519_ephemeral()?;
                Ok((eph.public.to_vec(), None))
            }
            EphemeralMechanism::Kyber768 { fingerprint } => {
                let (ciphertext, shared_secret) = self.kyber_encapsulate(fingerprint)?;
                Ok((ciphertext, Some(shared_secret)))
            }
        }
    }
    /// Override the locally generated X25519 ephemeral key with a deterministic value.
    ///
    /// Returns the derived public key so callers can advertise it in outbound `KeyUpdate` frames.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::InertRandomMaterial`] when the supplied secret bytes are all zero.
    pub fn set_local_ephemeral_x25519(
        &mut self,
        secret_bytes: [u8; 32],
    ) -> Result<Vec<u8>, HandshakeError> {
        if secret_bytes.iter().all(|&byte| byte == 0) {
            return Err(HandshakeError::InertRandomMaterial {
                operation: "X25519 ephemeral secret",
            });
        }
        let secret_bytes = Zeroizing::new(secret_bytes);
        let secret = StaticSecret::from(*secret_bytes);
        let eph = X25519Ephemeral::from_secret(secret);
        let public = eph.public.to_vec();
        self.local_ephemeral = Some(EphemeralState::X25519(eph));
        Ok(public)
    }
    /// Configure the remote Kyber public key expected for HPKE handshakes.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::InvalidKyberPublicKeyLength`] if the key length is unexpected,
    /// [`HandshakeError::InvalidKyberPublicKey`] when the bytes fail validation, and
    /// [`HandshakeError::KyberFingerprintMismatch`] if the fingerprint does not match the expected
    /// value.
    pub fn set_kyber_remote_public(
        &mut self,
        expected_fingerprint: Hash,
        public_key: &[u8],
    ) -> Result<(), HandshakeError> {
        let expected_len = self.kem_suite.public_key_len();
        if public_key.len() != expected_len {
            return Err(HandshakeError::InvalidKyberPublicKeyLength {
                expected: expected_len,
                found: public_key.len(),
            });
        }
        self.kem_suite
            .validate_public_key(public_key)
            .map_err(|_| HandshakeError::InvalidKyberPublicKey)?;
        validate_kyber_public_not_all_zero(public_key)
            .map_err(|()| HandshakeError::InvalidKyberPublicKey)?;
        let fingerprint = fingerprint_kyber_public(public_key, self.kem_suite);
        if fingerprint != expected_fingerprint {
            return Err(HandshakeError::KyberFingerprintMismatch {
                expected: expected_fingerprint,
                found: fingerprint,
            });
        }
        self.kyber_remote_public = Some(public_key.to_vec());
        self.kyber_remote_fingerprint = Some(fingerprint);
        Ok(())
    }
    /// Configure the local Kyber secret key used to decapsulate remote HPKE payloads.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::InvalidKyberSecretKeyLength`] if the key length is unexpected and
    /// [`HandshakeError::InvalidKyberSecretKey`] when the bytes fail validation.
    pub fn set_kyber_local_secret(&mut self, secret_key: &[u8]) -> Result<(), HandshakeError> {
        let expected_len = self.kem_suite.secret_key_len();
        if secret_key.len() != expected_len {
            return Err(HandshakeError::InvalidKyberSecretKeyLength {
                expected: expected_len,
                found: secret_key.len(),
            });
        }
        self.kem_suite
            .validate_secret_key(secret_key)
            .map_err(|_| HandshakeError::InvalidKyberSecretKey)?;
        validate_kyber_secret_not_all_zero(secret_key)
            .map_err(|()| HandshakeError::InvalidKyberSecretKey)?;
        self.kyber_local_public = None;
        self.kyber_local_fingerprint = None;
        self.kyber_local_secret = Some(Zeroizing::new(secret_key.to_vec()));
        Ok(())
    }
    /// Configure the local Kyber key pair used for outbound identity binding and decapsulation.
    ///
    /// # Errors
    ///
    /// Returns Kyber public- or secret-key validation errors when either byte
    /// slice does not match the configured ML-KEM profile.
    pub fn set_kyber_local_key_pair(
        &mut self,
        public_key: &[u8],
        secret_key: &[u8],
    ) -> Result<(), HandshakeError> {
        let expected_public_len = self.kem_suite.public_key_len();
        if public_key.len() != expected_public_len {
            return Err(HandshakeError::InvalidKyberPublicKeyLength {
                expected: expected_public_len,
                found: public_key.len(),
            });
        }
        self.kem_suite
            .validate_public_key(public_key)
            .map_err(|_| HandshakeError::InvalidKyberPublicKey)?;
        validate_kyber_public_not_all_zero(public_key)
            .map_err(|()| HandshakeError::InvalidKyberPublicKey)?;
        let fingerprint = fingerprint_kyber_public(public_key, self.kem_suite);
        let expected_secret_len = self.kem_suite.secret_key_len();
        if secret_key.len() != expected_secret_len {
            return Err(HandshakeError::InvalidKyberSecretKeyLength {
                expected: expected_secret_len,
                found: secret_key.len(),
            });
        }
        self.kem_suite
            .validate_secret_key(secret_key)
            .map_err(|_| HandshakeError::InvalidKyberSecretKey)?;
        validate_kyber_secret_not_all_zero(secret_key)
            .map_err(|()| HandshakeError::InvalidKyberSecretKey)?;
        validate_mlkem_key_pair(self.kem_suite, public_key, secret_key)
            .map_err(|err| handshake_error_from_mlkem(&err))?;
        self.kyber_local_public = Some(public_key.to_vec());
        self.kyber_local_fingerprint = Some(fingerprint);
        self.kyber_local_secret = Some(Zeroizing::new(secret_key.to_vec()));
        Ok(())
    }
    /// Construct a signed `KeyUpdate` frame for the provided session parameters.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::UnsupportedAlgorithm`] if the signer is not Ed25519 and propagates
    /// failures from suite-specific outbound ephemeral generation and local `KeyUpdate` signing.
    pub fn build_key_update(
        &mut self,
        session_id: Hash,
        suite: &EncryptionSuite,
        protocol_version: u16,
        key_counter: u64,
        signer: &PrivateKey,
    ) -> Result<KeyUpdate, HandshakeError> {
        if signer.algorithm() != Algorithm::Ed25519 {
            return Err(HandshakeError::UnsupportedAlgorithm(signer.algorithm()));
        }
        Self::validate_key_update_protocol_version(protocol_version)?;
        self.validate_outbound_key_counter(session_id, key_counter)?;
        let (pub_ephemeral, shared_secret) = self.outbound_ephemeral_material(suite)?;
        let mut frame = KeyUpdate {
            session_id,
            suite: *suite,
            protocol_version,
            pub_ephemeral,
            key_counter,
            signature: [0u8; 64],
        };
        let transcript = key_update_transcript_bytes(&frame)?;
        let signature = Signature::try_new(signer, &transcript).map_err(HandshakeError::Signing)?;
        frame.signature.copy_from_slice(signature.payload());
        let transport_material = shared_secret
            .as_ref()
            .map(|shared| {
                let sts_root = streaming_crypto::derive_sts_root(shared.as_ref())?;
                let transport =
                    streaming_crypto::derive_transport_keys_from_sts_root(&sts_root, self.role)?;
                Ok::<_, HandshakeError>((sts_root, transport))
            })
            .transpose()?;
        self.record_outbound_key_update(session_id, suite, key_counter)?;
        if let Some((sts_root, transport)) = transport_material {
            self.sts_root = Some(Zeroizing::new(sts_root));
            self.transport_keys = Some(transport);
        }
        Ok(frame)
    }
    fn record_outbound_key_update(
        &mut self,
        session_id: Hash,
        suite: &EncryptionSuite,
        key_counter: u64,
    ) -> Result<(), HandshakeError> {
        if self.session_id != Some(session_id) {
            self.reset_for_new_session();
            self.session_id = Some(session_id);
        }
        let negotiated_suite = self.key_state.suite().copied();
        self.key_state
            .restore(Some(key_counter), negotiated_suite)?;
        self.suite = Some(*suite);
        Ok(())
    }
    fn validate_outbound_key_counter(
        &self,
        session_id: Hash,
        key_counter: u64,
    ) -> Result<(), HandshakeError> {
        if key_counter == 0 {
            return Err(StreamingCryptoError::InvalidKeyCounter { found: key_counter }.into());
        }
        if self.session_id == Some(session_id)
            && let Some(previous) = self.key_state.last_counter()
            && key_counter <= previous
        {
            return Err(StreamingCryptoError::NonMonotonicKeyCounter {
                previous,
                found: key_counter,
            }
            .into());
        }
        Ok(())
    }
    fn validate_key_update_protocol_version(protocol_version: u16) -> Result<(), HandshakeError> {
        if protocol_version == 0 {
            return Err(StreamingCryptoError::InvalidProtocolVersion {
                found: protocol_version,
            }
            .into());
        }
        Ok(())
    }
    /// Process a remote `KeyUpdate` frame, verifying its signature and updating transport keys.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::UnsupportedAlgorithm`] when the remote identity uses a non-Ed25519
    /// algorithm, [`HandshakeError::BadSignature`] if signature verification fails, and propagates
    /// other [`HandshakeError`] variants emitted while recording the frame or deriving keys.
    pub fn process_remote_key_update(
        &mut self,
        frame: &KeyUpdate,
        remote_identity: &PublicKey,
    ) -> Result<&TransportKeys, HandshakeError> {
        let message = key_update_transcript_bytes(frame)?;
        let (algorithm, pk_bytes) = remote_identity
            .try_to_bytes()
            .map_err(|_| HandshakeError::BadSignature)?;
        if algorithm != Algorithm::Ed25519 {
            return Err(HandshakeError::UnsupportedAlgorithm(algorithm));
        }
        let verifying_key =
            crate::ed25519_parse_public_key(pk_bytes).map_err(|_| HandshakeError::BadSignature)?;
        verifying_key
            .verify(&message, frame.signature.as_slice())
            .map_err(|_| HandshakeError::BadSignature)?;
        let session_changed = self.session_id != Some(frame.session_id);
        let suite = frame.suite;
        let mut next_key_state = if session_changed {
            KeyUpdateState::default()
        } else {
            self.key_state
        };
        next_key_state
            .record(frame)
            .map_err(Self::map_key_update_state_error)?;
        let shared_secret_bytes = match suite_ephemeral_mechanism(&suite)? {
            EphemeralMechanism::X25519 => {
                const X25519_PUBLIC_LEN: usize = 32;
                let state = self.ensure_x25519_ephemeral()?;
                let remote_bytes: [u8; X25519_PUBLIC_LEN] =
                    frame.pub_ephemeral.as_slice().try_into().map_err(|_| {
                        StreamingCryptoError::InvalidEphemeralPublicKey {
                            expected: X25519_PUBLIC_LEN,
                            found: frame.pub_ephemeral.len(),
                        }
                    })?;
                let remote = decode_x25519_ephemeral_public_key(remote_bytes)?;
                state.shared_secret(&remote)?
            }
            EphemeralMechanism::Kyber768 { fingerprint } => self
                .kyber_shared_secret_from_ciphertext(fingerprint, frame.pub_ephemeral.as_slice())?,
        };
        let sts_root = streaming_crypto::derive_sts_root(shared_secret_bytes.as_ref())?;
        let transport =
            streaming_crypto::derive_transport_keys_from_sts_root(&sts_root, self.role)?;
        if session_changed {
            self.reset_for_new_session();
            self.session_id = Some(frame.session_id);
        }
        self.key_state = next_key_state;
        self.suite = Some(suite);
        self.sts_root = Some(Zeroizing::new(sts_root));
        let transport = self.transport_keys.insert(transport);
        Ok(&*transport)
    }
    /// Process a remote `ContentKeyUpdate` frame, enforcing counter monotonicity and returning the
    /// decrypted GCK bytes.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::SuiteNotNegotiated`] if no content-encryption suite has been
    /// recorded, [`HandshakeError::MissingTransportKeys`] when the key update handshake has not yet
    /// derived transport keys, [`HandshakeError::MalformedWrappedKey`] when the wrapped payload is
    /// shorter than the suite nonce, [`HandshakeError::InvalidGroupContentKeyLength`] when the
    /// unwrapped GCK is not 32 bytes, or [`HandshakeError::Crypto`] if the GCK cannot be unwrapped.
    pub fn process_content_key_update(
        &mut self,
        frame: &ContentKeyUpdate,
    ) -> Result<Vec<u8>, HandshakeError> {
        let suite = self.suite.ok_or(HandshakeError::SuiteNotNegotiated)?;
        let transport = self
            .transport_keys
            .as_ref()
            .ok_or(HandshakeError::MissingTransportKeys)?;
        let nonce_len = streaming_crypto::nonce_len_for_suite(&suite);
        if frame.gck_wrapped.len() < nonce_len {
            return Err(HandshakeError::MalformedWrappedKey {
                expected: nonce_len,
                found: frame.gck_wrapped.len(),
            });
        }
        self.validate_content_key_progression(frame)?;
        let (nonce, ciphertext) = frame.gck_wrapped.split_at(nonce_len);
        let gck = streaming_crypto::unwrap_gck(
            &suite,
            &transport.recv,
            nonce,
            ciphertext,
            frame.content_key_id,
            frame.valid_from_segment,
        )
        .map_err(Self::map_group_content_key_error)?;
        Self::validate_group_content_key_len(gck.as_slice())?;
        self.content_state.record(frame)?;
        self.latest_gck = Some(Zeroizing::new(gck.clone()));
        Ok(gck)
    }
    /// Construct a `ContentKeyUpdate` for the provided plaintext GCK and rotation metadata.
    ///
    /// # Errors
    ///
    /// Returns [`HandshakeError::SuiteNotNegotiated`] if no suite has been negotiated,
    /// [`HandshakeError::MissingTransportKeys`] when transport keys are unavailable,
    /// [`HandshakeError::InvalidGroupContentKeyLength`] when the plaintext GCK is not 32 bytes,
    /// and propagates lower-level crypto/material validation errors.
    pub fn build_content_key_update(
        &mut self,
        gck_plaintext: &[u8],
        content_key_id: u64,
        valid_from_segment: u64,
    ) -> Result<ContentKeyUpdate, HandshakeError> {
        let suite = self.suite.ok_or(HandshakeError::SuiteNotNegotiated)?;
        let transport = self
            .transport_keys
            .as_ref()
            .ok_or(HandshakeError::MissingTransportKeys)?;
        Self::validate_group_content_key_len(gck_plaintext)?;
        self.validate_content_key_progression_values(content_key_id, valid_from_segment)?;
        let nonce_len = streaming_crypto::nonce_len_for_suite(&suite);
        let nonce = random_gck_nonce_from_rng(&mut SysRng, nonce_len)?;
        let gck_wrapped = streaming_crypto::wrap_gck(
            &suite,
            &transport.send,
            &nonce,
            gck_plaintext,
            content_key_id,
            valid_from_segment,
        )?;
        let update = ContentKeyUpdate {
            content_key_id,
            gck_wrapped,
            valid_from_segment,
        };
        self.content_state.record(&update)?;
        self.latest_gck = Some(Zeroizing::new(gck_plaintext.to_vec()));
        Ok(update)
    }
    fn validate_content_key_progression(
        &self,
        frame: &ContentKeyUpdate,
    ) -> Result<(), HandshakeError> {
        self.validate_content_key_progression_values(frame.content_key_id, frame.valid_from_segment)
    }
    fn validate_content_key_progression_values(
        &self,
        content_key_id: u64,
        valid_from_segment: u64,
    ) -> Result<(), HandshakeError> {
        if let Some(previous) = self.content_state.last_id()
            && content_key_id <= previous
        {
            return Err(StreamingCryptoError::ContentKeyRegression {
                previous,
                found: content_key_id,
            }
            .into());
        }
        if let Some(previous) = self.content_state.last_valid_from()
            && valid_from_segment < previous
        {
            return Err(StreamingCryptoError::InvalidValidFrom {
                previous,
                found: valid_from_segment,
            }
            .into());
        }
        Ok(())
    }
    fn map_group_content_key_error(err: StreamingCryptoError) -> HandshakeError {
        match err {
            StreamingCryptoError::InvalidGroupContentKeyLength { expected, found } => {
                HandshakeError::InvalidGroupContentKeyLength { expected, found }
            }
            other => other.into(),
        }
    }
    fn map_key_update_state_error(err: StreamingCryptoError) -> HandshakeError {
        match err {
            StreamingCryptoError::InvalidEphemeralPublicKey { expected, found } => {
                HandshakeError::InvalidEphemeralPublicKey { expected, found }
            }
            other => other.into(),
        }
    }
    fn ensure_x25519_ephemeral(&mut self) -> Result<&mut X25519Ephemeral, HandshakeError> {
        if self.local_ephemeral.is_none() {
            self.local_ephemeral = Some(EphemeralState::X25519(X25519Ephemeral::new_random()?));
        }
        match self.local_ephemeral.as_mut() {
            Some(EphemeralState::X25519(inner)) => Ok(inner),
            None => Err(HandshakeError::InvalidSnapshot(
                "x25519 ephemeral initialization failed",
            )),
        }
    }
    fn kyber_encapsulate(
        &self,
        _fingerprint: &Hash,
    ) -> Result<(Vec<u8>, EphemeralSharedSecret), HandshakeError> {
        let public_bytes = self
            .kyber_remote_public
            .as_ref()
            .ok_or(HandshakeError::MissingKyberRemotePublic)?;
        self.kem_suite
            .validate_public_key(public_bytes.as_slice())
            .map_err(|_| HandshakeError::InvalidKyberPublicKey)?;
        validate_kyber_public_not_all_zero(public_bytes.as_slice())
            .map_err(|()| HandshakeError::InvalidKyberPublicKey)?;
        let (shared_secret, ciphertext) =
            encapsulate_mlkem_from_os(self.kem_suite, public_bytes.as_slice())
                .map_err(|_| HandshakeError::InvalidKyberPublicKey)?;
        debug_assert_eq!(
            shared_secret.as_bytes().len(),
            self.kem_suite.shared_secret_len()
        );
        debug_assert_eq!(ciphertext.as_bytes().len(), self.kem_suite.ciphertext_len());
        let mut secret_bytes = Zeroizing::new([0u8; 32]);
        secret_bytes.copy_from_slice(shared_secret.as_bytes());
        Ok((ciphertext.as_bytes().to_vec(), secret_bytes))
    }
    fn kyber_shared_secret_from_ciphertext(
        &self,
        fingerprint: &Hash,
        ciphertext: &[u8],
    ) -> Result<EphemeralSharedSecret, HandshakeError> {
        let stored_fingerprint = self
            .kyber_remote_fingerprint
            .ok_or(HandshakeError::MissingKyberRemotePublic)?;
        if stored_fingerprint != *fingerprint {
            return Err(HandshakeError::KyberFingerprintMismatch {
                expected: stored_fingerprint,
                found: *fingerprint,
            });
        }
        let secret_bytes = self
            .kyber_local_secret
            .as_ref()
            .ok_or(HandshakeError::MissingKyberLocalSecret)?;
        let expected_len = self.kem_suite.ciphertext_len();
        if ciphertext.len() != expected_len {
            return Err(HandshakeError::InvalidEphemeralPublicKey {
                expected: expected_len,
                found: ciphertext.len(),
            });
        }
        self.kem_suite
            .validate_secret_key(secret_bytes.as_ref())
            .map_err(|_| HandshakeError::InvalidKyberSecretKey)?;
        validate_kyber_secret_not_all_zero(secret_bytes.as_ref())
            .map_err(|()| HandshakeError::InvalidKyberSecretKey)?;
        self.kem_suite
            .validate_ciphertext(ciphertext)
            .map_err(|_| HandshakeError::InvalidKyberCiphertext)?;
        let shared = decapsulate_mlkem(self.kem_suite, secret_bytes.as_ref(), ciphertext)
            .map_err(|_| HandshakeError::InvalidKyberCiphertext)?;
        let mut out = Zeroizing::new([0u8; 32]);
        out.copy_from_slice(shared.as_bytes());
        Ok(out)
    }
}
impl FeedbackState {
    fn record_stream_id(&mut self, stream_id: Hash) -> Result<(), HandshakeError> {
        match self.stream_id {
            Some(expected) if expected != stream_id => {
                Err(HandshakeError::FeedbackStreamMismatch {
                    expected,
                    found: stream_id,
                })
            }
            Some(_) => Ok(()),
            None => {
                self.stream_id = Some(stream_id);
                Ok(())
            }
        }
    }
    fn snapshot(&self) -> FeedbackStateSnapshot {
        FeedbackStateSnapshot {
            parity_chunks: self.parity_chunks,
            hints_received: self.hints_received,
            reports_received: self.reports_received,
            loss_ewma_q16: self.loss_ewma_q16,
            last_delivered_sequence: self.last_delivered_sequence,
            latest_parity_applied: self.latest_parity_applied,
            latest_fec_budget: self.latest_fec_budget,
            report_interval_ms: self.report_interval_ms,
            latency_gradient_q16: self.latency_gradient_q16,
            observed_rtt_ms: self.observed_rtt_ms,
        }
    }
}
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn ewma_update(current: u32, sample: u32) -> u32 {
    if current == sample {
        return current;
    }
    let diff = i64::from(sample) - i64::from(current);
    let update = ((diff * i64::from(FEEDBACK_ALPHA_FP)) + (1 << (FEEDBACK_FP_SHIFT - 1)))
        >> FEEDBACK_FP_SHIFT;
    let mut next = i64::from(current) + update;
    if next < 0 {
        next = 0;
    }
    next.clamp(0, i64::from(u32::MAX)) as u32
}
fn clamp_feedback_loss_q16(loss_q16: u32) -> u32 {
    loss_q16.min(FEEDBACK_MAX_LOSS_Q16)
}
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn loss_percent_to_q16(loss_percent_x100: u16) -> Option<u32> {
    let bounded_loss = loss_percent_x100.min(MAX_LOSS_PERCENT_X100);
    let ratio = f64::from(bounded_loss) / f64::from(MAX_LOSS_PERCENT_X100);
    if !ratio.is_finite() || ratio.is_sign_negative() {
        return None;
    }
    let scaled = (ratio * f64::from(1u32 << FEEDBACK_FP_SHIFT)).round();
    if scaled < 0.0 {
        Some(0)
    } else if scaled > f64::from(u32::MAX) {
        Some(u32::MAX)
    } else {
        Some(scaled as u32)
    }
}
#[allow(clippy::cast_possible_truncation)]
fn parity_from_loss_fp(loss_fp: u32) -> u8 {
    let scaled = (u64::from(loss_fp) * 5) / 4;
    let adjusted = (scaled + u64::from(FEEDBACK_OFFSET_FP)) * u64::from(FEC_WINDOW_CHUNKS);
    let parity = ((adjusted + u64::from(FEEDBACK_CEIL_BIAS)) >> FEEDBACK_FP_SHIFT)
        .min(u64::from(MAX_PARITY_CHUNKS));
    parity as u8
}
/// Canonical Norito transcript used for signing and verifying `KeyUpdate` frames.
#[derive(Clone, norito::derive::NoritoSerialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::streaming::KeyUpdateTranscript")]
struct KeyUpdateTranscript {
    session_id: Hash,
    suite: EncryptionSuite,
    protocol_version: u16,
    pub_ephemeral: Vec<u8>,
    key_counter: u64,
}
/// Produce the canonical byte representation of a `KeyUpdate` frame used for signing.
///
/// # Errors
///
/// Returns [`norito::Error`] if the transcript cannot be serialized with the Norito codec.
pub fn key_update_transcript_bytes(frame: &KeyUpdate) -> Result<Vec<u8>, norito::Error> {
    let payload = KeyUpdateTranscript {
        session_id: frame.session_id,
        suite: frame.suite,
        protocol_version: frame.protocol_version,
        pub_ephemeral: frame.pub_ephemeral.clone(),
        key_counter: frame.key_counter,
    };
    norito::to_bytes(&payload)
}
#[cfg(test)]
mod key_update_tests {
    use super::*;
    use soranet_pq::generate_mlkem_keypair_from_os;
    fn mlkem_secret_embedded_public_range(suite: MlKemSuite) -> core::ops::Range<usize> {
        const PUBLIC_HASH_AND_REJECTION_SEED_BYTES: usize = 64;
        let start =
            suite.secret_key_len() - suite.public_key_len() - PUBLIC_HASH_AND_REJECTION_SEED_BYTES;
        start..start + suite.public_key_len()
    }
    fn mlkem_secret_embedded_public_hash_range(suite: MlKemSuite) -> core::ops::Range<usize> {
        const PUBLIC_KEY_HASH_BYTES: usize = 32;
        const PUBLIC_HASH_AND_REJECTION_SEED_BYTES: usize = 64;
        let start = suite.secret_key_len() - PUBLIC_HASH_AND_REJECTION_SEED_BYTES;
        start..start + PUBLIC_KEY_HASH_BYTES
    }
    fn mlkem_public_key_hash(public_key: &[u8]) -> [u8; 32] {
        let digest = Sha3_256::digest(public_key);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }
    fn mlkem_secret_with_zero_embedded_public_key(secret_key: &[u8]) -> Vec<u8> {
        let suite = STREAMING_DEFAULT_KEM_SUITE;
        let mut mutated = secret_key.to_vec();
        let public_range = mlkem_secret_embedded_public_range(suite);
        mutated[public_range.clone()].fill(0);
        let public_hash = mlkem_public_key_hash(&mutated[public_range]);
        mutated[mlkem_secret_embedded_public_hash_range(suite)].copy_from_slice(&public_hash);
        mutated
    }
    struct FixedTryRng {
        byte: u8,
    }
    const ED25519_SMALL_ORDER_POINT: [u8; 32] = [
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    const ED25519_NONCANONICAL_IDENTITY: [u8; 32] = [
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80,
    ];
    impl TryRng for FixedTryRng {
        type Error = SysError;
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
    #[test]
    fn x25519_ephemeral_new_random_derives_nonzero_public_key() {
        let ephemeral = X25519Ephemeral::new_random().expect("random x25519 ephemeral");
        assert_ne!(ephemeral.public, [0u8; 32]);
    }
    #[test]
    fn x25519_ephemeral_new_random_rejects_all_zero_secret_material() {
        let mut rng = FixedTryRng { byte: 0 };
        let err = match X25519Ephemeral::new_random_from_rng(&mut rng) {
            Ok(_) => panic!("all-zero X25519 ephemeral secret must fail"),
            Err(err) => err,
        };
        match err {
            HandshakeError::InertRandomMaterial { operation } => {
                assert_eq!(operation, "X25519 ephemeral secret");
            }
            other => panic!("expected inert random material error, got {other:?}"),
        }
    }
    #[test]
    fn set_local_ephemeral_x25519_rejects_all_zero_secret_material() {
        let mut session = StreamingSession::new(CapabilityRole::Viewer);
        let err = session
            .set_local_ephemeral_x25519([0_u8; 32])
            .expect_err("all-zero deterministic X25519 ephemeral secret must fail");
        match err {
            HandshakeError::InertRandomMaterial { operation } => {
                assert_eq!(operation, "X25519 ephemeral secret");
            }
            other => panic!("expected inert material error, got {other:?}"),
        }
        assert!(session.local_ephemeral.is_none());
    }
    #[test]
    fn random_gck_nonce_rejects_all_zero_material() {
        let mut rng = FixedTryRng { byte: 0 };
        let err = match random_gck_nonce_from_rng(&mut rng, 24) {
            Ok(_) => panic!("all-zero GCK nonce must fail"),
            Err(err) => err,
        };
        match err {
            HandshakeError::InertRandomMaterial { operation } => {
                assert_eq!(operation, "GCK wrap nonce");
            }
            other => panic!("expected inert random material error, got {other:?}"),
        }
    }
    #[test]
    fn key_material_debug_omits_the_kyber_secret_key() {
        let identity = KeyPair::try_from_seed(vec![0x72; 32], Algorithm::Ed25519)
            .expect("seeded streaming identity");
        let mut material = StreamingKeyMaterial::new(identity).expect("streaming key material");
        let pair = generate_mlkem_keypair_from_os(STREAMING_DEFAULT_KEM_SUITE)
            .expect("generate kyber keypair");
        material
            .set_kyber_keys(&pair.public_key, pair.secret_key.as_ref())
            .expect("install kyber keys");
        let printed = format!("{material:?}");
        // The derived form printed the secret as a decimal byte list.
        let secret = format!("{:?}", &pair.secret_key[..8]);
        assert!(!printed.contains(secret.trim_matches(['[', ']'])));
        assert!(printed.contains(r#"kyber_secret: Some("[REDACTED]")"#));
    }
    #[test]
    fn snapshot_session_key_is_deterministic_and_domain_separated() {
        let identity = KeyPair::try_from_seed(vec![0x71; 32], Algorithm::Ed25519)
            .expect("seeded streaming identity");
        let material = StreamingKeyMaterial::new(identity).expect("streaming key material");
        let first = material.snapshot_session_key();
        let second = material.snapshot_session_key();
        let (_, private_bytes) = material.identity().private_key().to_bytes();
        let private = Zeroizing::new(private_bytes);
        let mut hasher = Sha3_256::new();
        hasher.update(SNAPSHOT_KEY_DOMAIN);
        hasher.update(&*private);
        let expected = hasher.finalize().to_vec();
        assert_eq!(first.payload(), second.payload());
        assert_eq!(first.payload(), expected.as_slice());
    }
    #[test]
    fn x25519_content_key_update_roundtrips_after_key_exchange() {
        let publisher_keys = KeyPair::try_from_seed(vec![0x5A; 32], Algorithm::Ed25519)
            .expect("seeded publisher Ed25519 keypair");
        let viewer_keys = KeyPair::try_from_seed(vec![0xA5; 32], Algorithm::Ed25519)
            .expect("seeded viewer Ed25519 keypair");
        let suite = EncryptionSuite::X25519ChaCha20Poly1305([0x42; 32]);
        let session_id = [0xC7; 32];
        let mut publisher_session = StreamingSession::new(CapabilityRole::Publisher);
        publisher_session
            .set_local_ephemeral_x25519([0x11; 32])
            .expect("deterministic x25519 ephemeral");
        let publisher_update = publisher_session
            .build_key_update(session_id, &suite, 1, 1, publisher_keys.private_key())
            .expect("publisher key update");
        let mut viewer_session = StreamingSession::new(CapabilityRole::Viewer);
        viewer_session
            .set_local_ephemeral_x25519([0x22; 32])
            .expect("deterministic x25519 ephemeral");
        viewer_session
            .process_remote_key_update(&publisher_update, publisher_keys.public_key())
            .expect("viewer transport keys");
        let viewer_update = viewer_session
            .build_key_update(session_id, &suite, 1, 2, viewer_keys.private_key())
            .expect("viewer key update");
        publisher_session
            .process_remote_key_update(&viewer_update, viewer_keys.public_key())
            .expect("publisher transport keys");
        let gck_plaintext = [0xAB; GROUP_CONTENT_KEY_LEN];
        let content_update = publisher_session
            .build_content_key_update(&gck_plaintext, 1, 1)
            .expect("content key update");
        let decrypted_gck = viewer_session
            .process_content_key_update(&content_update)
            .expect("decrypted group content key");
        assert_eq!(decrypted_gck, gck_plaintext);
        assert_eq!(
            publisher_session.latest_gck(),
            Some(gck_plaintext.as_slice())
        );
        assert_eq!(viewer_session.latest_gck(), Some(gck_plaintext.as_slice()));
    }
    #[test]
    fn kyber_content_key_update_roundtrips_after_key_exchange() {
        let publisher_keys = KeyPair::try_from_seed(vec![0x6B; 32], Algorithm::Ed25519)
            .expect("seeded publisher Ed25519 keypair");
        let viewer_kyber = generate_mlkem_keypair_from_os(STREAMING_DEFAULT_KEM_SUITE)
            .expect("viewer streaming ML-KEM keypair");
        let viewer_fingerprint =
            kyber_public_fingerprint(&viewer_kyber.public_key).expect("viewer kyber fingerprint");
        let suite = EncryptionSuite::Kyber768XChaCha20Poly1305(viewer_fingerprint);
        let session_id = [0xD7; 32];
        let mut publisher_session = StreamingSession::new(CapabilityRole::Publisher);
        publisher_session
            .set_kyber_remote_public(viewer_fingerprint, &viewer_kyber.public_key)
            .expect("publisher remote kyber key");
        let publisher_update = publisher_session
            .build_key_update(session_id, &suite, 1, 1, publisher_keys.private_key())
            .expect("publisher key update");
        let mut viewer_session = StreamingSession::new(CapabilityRole::Viewer);
        viewer_session
            .set_kyber_remote_public(viewer_fingerprint, &viewer_kyber.public_key)
            .expect("viewer suite kyber fingerprint");
        viewer_session
            .set_kyber_local_key_pair(&viewer_kyber.public_key, viewer_kyber.secret_key.as_ref())
            .expect("viewer local kyber keypair");
        viewer_session
            .process_remote_key_update(&publisher_update, publisher_keys.public_key())
            .expect("viewer transport keys");
        let gck_plaintext = [0xCD; GROUP_CONTENT_KEY_LEN];
        let content_update = publisher_session
            .build_content_key_update(&gck_plaintext, 1, 1)
            .expect("content key update");
        let decrypted_gck = viewer_session
            .process_content_key_update(&content_update)
            .expect("decrypted group content key");
        assert_eq!(decrypted_gck, gck_plaintext);
        assert_eq!(
            publisher_session.latest_gck(),
            Some(gck_plaintext.as_slice())
        );
        assert_eq!(viewer_session.latest_gck(), Some(gck_plaintext.as_slice()));
    }
    #[test]
    fn kyber_public_fingerprint_rejects_all_zero_public_key() {
        let all_zero_public = vec![0_u8; STREAMING_DEFAULT_KEM_SUITE.public_key_len()];
        let err = kyber_public_fingerprint(&all_zero_public)
            .expect_err("all-zero Kyber public key must not get a fingerprint");
        assert!(matches!(err, KeyMaterialError::InvalidKyberPublicKey));
    }
    #[test]
    fn streaming_key_material_rejects_all_zero_kyber_material() {
        let identity = KeyPair::try_from_seed(vec![0x92; 32], Algorithm::Ed25519)
            .expect("seeded streaming identity");
        let kyber_pair = generate_mlkem_keypair_from_os(STREAMING_DEFAULT_KEM_SUITE)
            .expect("streaming ML-KEM keypair");
        let all_zero_public = vec![0_u8; STREAMING_DEFAULT_KEM_SUITE.public_key_len()];
        let all_zero_secret = vec![0_u8; STREAMING_DEFAULT_KEM_SUITE.secret_key_len()];
        let embedded_public_zero_secret =
            mlkem_secret_with_zero_embedded_public_key(kyber_pair.secret_key.as_slice());
        let mut material =
            StreamingKeyMaterial::new(identity.clone()).expect("streaming key material");
        let err = material
            .set_kyber_keys(&all_zero_public, kyber_pair.secret_key.as_ref())
            .expect_err("all-zero Kyber public key must be rejected");
        assert!(matches!(err, KeyMaterialError::InvalidKyberPublicKey));
        let mut material =
            StreamingKeyMaterial::new(identity.clone()).expect("streaming key material");
        let err = material
            .set_kyber_keys(&kyber_pair.public_key, &all_zero_secret)
            .expect_err("all-zero Kyber secret key must be rejected");
        assert!(matches!(err, KeyMaterialError::InvalidKyberSecretKey));
        let mut material = StreamingKeyMaterial::new(identity).expect("streaming key material");
        let err = material
            .set_kyber_keys(&kyber_pair.public_key, &embedded_public_zero_secret)
            .expect_err("all-zero embedded Kyber public key must be rejected");
        assert!(matches!(err, KeyMaterialError::InvalidKyberSecretKey));
    }
    #[test]
    fn streaming_session_rejects_all_zero_kyber_material() {
        let kyber_pair = generate_mlkem_keypair_from_os(STREAMING_DEFAULT_KEM_SUITE)
            .expect("streaming ML-KEM keypair");
        let all_zero_public = vec![0_u8; STREAMING_DEFAULT_KEM_SUITE.public_key_len()];
        let all_zero_secret = vec![0_u8; STREAMING_DEFAULT_KEM_SUITE.secret_key_len()];
        let embedded_public_zero_secret =
            mlkem_secret_with_zero_embedded_public_key(kyber_pair.secret_key.as_slice());
        let fingerprint = fingerprint_kyber_public(&all_zero_public, STREAMING_DEFAULT_KEM_SUITE);
        let mut session = StreamingSession::new(CapabilityRole::Viewer);
        let err = session
            .set_kyber_remote_public(fingerprint, &all_zero_public)
            .expect_err("all-zero remote Kyber public key must be rejected");
        assert!(matches!(err, HandshakeError::InvalidKyberPublicKey));
        let mut session = StreamingSession::new(CapabilityRole::Viewer);
        let err = session
            .set_kyber_local_secret(&all_zero_secret)
            .expect_err("all-zero local Kyber secret key must be rejected");
        assert!(matches!(err, HandshakeError::InvalidKyberSecretKey));
        let mut session = StreamingSession::new(CapabilityRole::Viewer);
        let err = session
            .set_kyber_local_secret(&embedded_public_zero_secret)
            .expect_err("all-zero embedded Kyber public key must be rejected");
        assert!(matches!(err, HandshakeError::InvalidKyberSecretKey));
        let mut session = StreamingSession::new(CapabilityRole::Viewer);
        let err = session
            .set_kyber_local_key_pair(&all_zero_public, kyber_pair.secret_key.as_ref())
            .expect_err("all-zero local Kyber public key must be rejected");
        assert!(matches!(err, HandshakeError::InvalidKyberPublicKey));
        let mut session = StreamingSession::new(CapabilityRole::Viewer);
        let err = session
            .set_kyber_local_key_pair(&kyber_pair.public_key, &all_zero_secret)
            .expect_err("all-zero local Kyber secret key must be rejected");
        assert!(matches!(err, HandshakeError::InvalidKyberSecretKey));
        let mut session = StreamingSession::new(CapabilityRole::Viewer);
        let err = session
            .set_kyber_local_key_pair(&kyber_pair.public_key, &embedded_public_zero_secret)
            .expect_err("all-zero embedded Kyber public key must be rejected");
        assert!(matches!(err, HandshakeError::InvalidKyberSecretKey));
    }
    #[test]
    fn kyber_inert_material_validators_reject_all_zero_keys() {
        assert!(validate_kyber_public_not_all_zero(&[0_u8; 32]).is_err());
        assert!(validate_kyber_secret_not_all_zero(&[0_u8; 32]).is_err());
        assert!(validate_kyber_public_not_all_zero(&[0_u8, 1]).is_ok());
        assert!(validate_kyber_secret_not_all_zero(&[0_u8, 1]).is_ok());
    }
    #[test]
    fn process_remote_key_update_rejects_malformed_remote_identity_without_state_change() {
        let publisher_keys = KeyPair::try_from_seed(vec![0x5A; 32], Algorithm::Ed25519)
            .expect("seeded Ed25519 keypair");
        let suite = EncryptionSuite::X25519ChaCha20Poly1305([0x42; 32]);
        let mut publisher_session = StreamingSession::new(CapabilityRole::Publisher);
        publisher_session
            .set_local_ephemeral_x25519([0x11; 32])
            .expect("deterministic x25519 ephemeral");
        let update = publisher_session
            .build_key_update([0xC7; 32], &suite, 1, 1, publisher_keys.private_key())
            .expect("key update");
        let malformed_identity =
            crate::PublicKey(crate::PublicKeyCompact::new(Algorithm::Ed25519, &[]));
        let mut viewer_session = StreamingSession::new(CapabilityRole::Viewer);
        viewer_session
            .set_local_ephemeral_x25519([0x22; 32])
            .expect("deterministic x25519 ephemeral");
        let err = viewer_session
            .process_remote_key_update(&update, &malformed_identity)
            .expect_err("malformed identity must fail before signature verification");
        assert!(matches!(err, HandshakeError::BadSignature));
        assert!(viewer_session.transport_keys().is_none());
        assert!(viewer_session.negotiated_suite().is_none());
    }
    #[test]
    fn process_remote_key_update_rejects_inert_or_weak_remote_identity_without_state_change() {
        let publisher_keys = KeyPair::try_from_seed(vec![0x5A; 32], Algorithm::Ed25519)
            .expect("seeded Ed25519 keypair");
        let suite = EncryptionSuite::X25519ChaCha20Poly1305([0x42; 32]);
        let mut publisher_session = StreamingSession::new(CapabilityRole::Publisher);
        publisher_session
            .set_local_ephemeral_x25519([0x11; 32])
            .expect("deterministic x25519 ephemeral");
        let update = publisher_session
            .build_key_update([0xC7; 32], &suite, 1, 1, publisher_keys.private_key())
            .expect("key update");
        for remote_identity in [
            [0u8; 32],
            ED25519_SMALL_ORDER_POINT,
            ED25519_NONCANONICAL_IDENTITY,
        ] {
            let remote_identity = crate::PublicKey(crate::PublicKeyCompact::new(
                Algorithm::Ed25519,
                &remote_identity,
            ));
            let mut viewer_session = StreamingSession::new(CapabilityRole::Viewer);
            viewer_session
                .set_local_ephemeral_x25519([0x22; 32])
                .expect("deterministic x25519 ephemeral");
            let err = viewer_session
                .process_remote_key_update(&update, &remote_identity)
                .expect_err("invalid identity must fail before state mutation");
            assert!(matches!(err, HandshakeError::BadSignature));
            assert!(viewer_session.transport_keys().is_none());
            assert!(viewer_session.negotiated_suite().is_none());
        }
    }
    #[test]
    fn process_remote_key_update_rejects_malformed_signature_r_without_state_change() {
        let publisher_keys = KeyPair::try_from_seed(vec![0x5A; 32], Algorithm::Ed25519)
            .expect("seeded Ed25519 keypair");
        let suite = EncryptionSuite::X25519ChaCha20Poly1305([0x42; 32]);
        let mut publisher_session = StreamingSession::new(CapabilityRole::Publisher);
        publisher_session
            .set_local_ephemeral_x25519([0x11; 32])
            .expect("deterministic x25519 ephemeral");
        let update = publisher_session
            .build_key_update([0xC7; 32], &suite, 1, 1, publisher_keys.private_key())
            .expect("key update");
        for invalid_r in [ED25519_SMALL_ORDER_POINT, ED25519_NONCANONICAL_IDENTITY] {
            let mut tampered = update.clone();
            tampered.signature[..32].copy_from_slice(&invalid_r);
            let mut viewer_session = StreamingSession::new(CapabilityRole::Viewer);
            viewer_session
                .set_local_ephemeral_x25519([0x22; 32])
                .expect("deterministic x25519 ephemeral");
            let err = viewer_session
                .process_remote_key_update(&tampered, publisher_keys.public_key())
                .expect_err("malformed signature R must fail before state mutation");
            assert!(matches!(err, HandshakeError::BadSignature));
            assert!(viewer_session.transport_keys().is_none());
            assert!(viewer_session.negotiated_suite().is_none());
        }
    }
}

#[cfg(test)]
mod captured_schema_tests;
