//! Admission token primitives for the `SoraNet` handshake.
//!
//! Tokens provide an optional alternative to memory-hard puzzles during relay admission. Each token
//! binds to a specific relay identity and handshake transcript hash and is signed with an ML-DSA
//! key managed by the relay or a delegated issuer.
//!
//! Persistent token-consumption snapshots use headered byte-canonical Norito
//! frames, are decoded under explicit limits, and are loaded only from stable
//! direct regular files.
use super::{
    replay_lock::ExclusiveLedgerLock,
    snapshot_file::{
        BoundedWriter, create_temporary_direct_regular_file, read_optional_bounded_regular_file,
    },
};
use blake3::Hasher;
#[cfg(test)]
use norito::encode_canonical;
use norito::{
    DecodeLimits, decode_canonical_with_limits,
    derive::{NoritoDeserialize, NoritoSerialize},
};
use rand_core::TryCryptoRng;
use soranet_pq::{MlDsaError, MlDsaPreparedVerifyingKey, MlDsaSuite, sign_mldsa_from_os};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use zeroize::{Zeroize as _, Zeroizing};
const TOKEN_MAGIC: &[u8; 4] = b"SNTK";
const BODY_DOMAIN: &[u8; 21] = b"soranet.token.body.v1";
const ID_DOMAIN: &[u8] = b"soranet.token.id.v1";
const ISSUER_DOMAIN: &[u8] = b"soranet.token.issuer.v1";
/// Length of the version-prefixed token body (excluding magic and signature).
const BODY_LEN: usize = 1 + 1 + 8 + 8 + 32 + 32 + 16 + 32;
/// Length of the domain-separated body signed by the issuer.
const SIGNING_BODY_LEN: usize = BODY_DOMAIN.len() + BODY_LEN - 1;
/// Minimum envelope length (magic + version-prefixed body + signature length prefix).
const MIN_FRAME_LEN: usize = TOKEN_MAGIC.len() + BODY_LEN + 2;
/// Flags defined for v1 tokens (all bits reserved).
const TOKEN_FLAG_MASK: u8 = 0;
const TOKEN_STORE_SNAPSHOT_BASE_LIMIT_BYTES: usize = 4 * 1024;
const TOKEN_STORE_SNAPSHOT_ENTRY_LIMIT_BYTES: usize = 128;
const TOKEN_STORE_SNAPSHOT_DECODE_MAX_NESTING_DEPTH_V1: usize = 8;
const TOKEN_STORE_SNAPSHOT_VERSION_V1: u8 = 1;
/// First-release hard ceiling for persistent admission-token replay entries.
pub const TOKEN_STORE_MAX_ENTRIES_V1: usize = 65_536;
fn clear_sensitive_vec(value: &mut Vec<u8>) {
    value.resize(value.capacity(), 0);
    value.zeroize();
}

struct TokenSigningBody([u8; SIGNING_BODY_LEN]);
impl TokenSigningBody {
    #[cfg(test)]
    fn as_slice(&self) -> &[u8] {
        &self.0
    }

    fn clear(&mut self) {
        self.0.zeroize();
    }
}
impl std::ops::Deref for TokenSigningBody {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl fmt::Debug for TokenSigningBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TokenSigningBody([REDACTED])")
    }
}
impl Drop for TokenSigningBody {
    fn drop(&mut self) {
        self.clear();
    }
}
/// Admission token issued by a relay operator or delegated gateway.
#[derive(PartialEq, Eq)]
pub struct AdmissionToken {
    /// Reserved flags (must be zero in v1).
    flags: u8,
    issued_at: u64,
    expires_at: u64,
    relay_id: [u8; 32],
    transcript_hash: [u8; 32],
    nonce: [u8; 16],
    issuer_fingerprint: [u8; 32],
    signature: Vec<u8>,
}
impl fmt::Debug for AdmissionToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AdmissionToken")
            .field("flags", &self.flags)
            .field("issued_at", &self.issued_at)
            .field("expires_at", &self.expires_at)
            .field("relay_id", &"[REDACTED]")
            .field("transcript_hash", &"[REDACTED]")
            .field("nonce", &"[REDACTED]")
            .field("issuer_fingerprint", &"[REDACTED]")
            .field("signature", &"[REDACTED]")
            .finish()
    }
}
impl AdmissionToken {
    fn zeroize_sensitive_fields(&mut self) {
        self.flags.zeroize();
        self.issued_at.zeroize();
        self.expires_at.zeroize();
        self.relay_id.zeroize();
        self.transcript_hash.zeroize();
        self.nonce.zeroize();
        self.issuer_fingerprint.zeroize();
        clear_sensitive_vec(&mut self.signature);
    }
}
impl Drop for AdmissionToken {
    fn drop(&mut self) {
        self.zeroize_sensitive_fields();
    }
}
impl AdmissionToken {
    /// Current token format version.
    pub const VERSION: u8 = 1;
    /// Deserialize a token frame.
    ///
    /// # Errors
    /// Returns [`DecodeError`] when the payload fails structural validation.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() < MIN_FRAME_LEN {
            return Err(DecodeError::Truncated {
                expected: MIN_FRAME_LEN,
                actual: bytes.len(),
            });
        }
        if &bytes[..TOKEN_MAGIC.len()] != TOKEN_MAGIC {
            return Err(DecodeError::BadMagic);
        }
        let version = bytes[TOKEN_MAGIC.len()];
        if version != Self::VERSION {
            return Err(DecodeError::UnsupportedVersion(version));
        }
        let mut cursor = TOKEN_MAGIC.len() + 1;
        let flags = read_token_field::<1>(bytes, &mut cursor)?[0];
        if flags & !TOKEN_FLAG_MASK != 0 {
            return Err(DecodeError::InvalidFlags(flags));
        }
        let issued_at = u64::from_be_bytes(read_token_field::<8>(bytes, &mut cursor)?);
        let expires_at = u64::from_be_bytes(read_token_field::<8>(bytes, &mut cursor)?);
        let relay_id = Zeroizing::new(read_token_field::<32>(bytes, &mut cursor)?);
        let transcript_hash = Zeroizing::new(read_token_field::<32>(bytes, &mut cursor)?);
        let nonce = Zeroizing::new(read_token_field::<16>(bytes, &mut cursor)?);
        let issuer_fingerprint = Zeroizing::new(read_token_field::<32>(bytes, &mut cursor)?);
        let sig_len = u16::from_be_bytes(read_token_field::<2>(bytes, &mut cursor)?) as usize;
        // Later field validation can still reject the frame. Keep the copied
        // bearer signature in a zeroizing owner until every check succeeds.
        let mut signature = Zeroizing::new(read_token_signature(bytes, &mut cursor, sig_len)?);
        if signature.is_empty() || signature.iter().all(|&byte| byte == 0) {
            return Err(DecodeError::InertSignature);
        }
        if issued_at >= expires_at {
            return Err(DecodeError::InvalidTemporalBounds);
        }
        if unix_time_from_secs(issued_at).is_none() {
            return Err(DecodeError::TimestampOutOfRange {
                field: "issued_at",
                value: issued_at,
            });
        }
        if unix_time_from_secs(expires_at).is_none() {
            return Err(DecodeError::TimestampOutOfRange {
                field: "expires_at",
                value: expires_at,
            });
        }
        Ok(Self {
            flags,
            issued_at,
            expires_at,
            relay_id: *relay_id,
            transcript_hash: *transcript_hash,
            nonce: *nonce,
            issuer_fingerprint: *issuer_fingerprint,
            signature: std::mem::take(&mut *signature),
        })
    }
    /// Try to serialize the token frame.
    ///
    /// # Errors
    /// Returns [`EncodeError`] when directly constructed token state cannot fit
    /// the v1 fixed-width frame.
    pub fn try_encode(&self) -> Result<Vec<u8>, EncodeError> {
        // A directly constructed oversized signature can make encoding fail
        // after the bearer body has already been staged.
        let mut out = Zeroizing::new(Vec::with_capacity(MIN_FRAME_LEN + self.signature.len()));
        out.extend_from_slice(TOKEN_MAGIC);
        out.push(Self::VERSION);
        out.push(self.flags);
        out.extend_from_slice(&self.issued_at.to_be_bytes());
        out.extend_from_slice(&self.expires_at.to_be_bytes());
        out.extend_from_slice(&self.relay_id);
        out.extend_from_slice(&self.transcript_hash);
        out.extend_from_slice(&self.nonce);
        out.extend_from_slice(&self.issuer_fingerprint);
        let sig_len =
            u16::try_from(self.signature.len()).map_err(|_| EncodeError::SignatureTooLong {
                max: usize::from(u16::MAX),
                actual: self.signature.len(),
            })?;
        out.extend_from_slice(&sig_len.to_be_bytes());
        out.extend_from_slice(&self.signature);
        Ok(std::mem::take(&mut *out))
    }
    /// Serialize the token frame.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        self.try_encode().unwrap_or_else(|_| TOKEN_MAGIC.to_vec())
    }
    /// Flags embedded in the token body. Reserved for future use (must be zero in v1).
    #[must_use]
    pub fn flags(&self) -> u8 {
        self.flags
    }
    /// UNIX timestamp (seconds) when the token becomes valid.
    #[must_use]
    pub fn issued_at(&self) -> u64 {
        self.issued_at
    }
    /// UNIX timestamp when the token becomes valid, if representable by [`SystemTime`].
    #[must_use]
    pub fn checked_issued_at(&self) -> Option<SystemTime> {
        unix_time_from_secs(self.issued_at)
    }
    /// UNIX timestamp (seconds) when the token expires.
    #[must_use]
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }
    /// UNIX timestamp when the token expires, if representable by [`SystemTime`].
    #[must_use]
    pub fn checked_expires_at(&self) -> Option<SystemTime> {
        unix_time_from_secs(self.expires_at)
    }
    /// Relay identifier bound into the token.
    #[must_use]
    pub fn relay_id(&self) -> &[u8; 32] {
        &self.relay_id
    }
    /// Transcript hash bound into the token.
    #[must_use]
    pub fn transcript_hash(&self) -> &[u8; 32] {
        &self.transcript_hash
    }
    /// Issuer fingerprint advertised in the token body.
    #[must_use]
    pub fn issuer_fingerprint(&self) -> &[u8; 32] {
        &self.issuer_fingerprint
    }
    /// Access the detached ML-DSA signature.
    #[must_use]
    pub fn signature(&self) -> &[u8] {
        &self.signature
    }
    /// Compute a stable token identifier used for revocation lists.
    #[must_use]
    pub fn token_id(&self) -> [u8; 32] {
        let mut hasher = Hasher::new();
        let body = self.body_bytes();
        hasher.update(ID_DOMAIN);
        hasher.update(&body[..]);
        hasher.update(self.signature());
        hasher.finalize().into()
    }
    /// Mint a new admission token using the provided issuer secret key.
    ///
    /// # Errors
    /// Returns [`MintError`] if either timestamp is not an exact whole Unix
    /// second, the time bounds are invalid, the provided issuer fingerprint
    /// does not match the signing key, random bytes cannot be generated, or
    /// signing fails.
    #[allow(clippy::too_many_arguments)]
    pub fn mint<R: TryCryptoRng>(
        suite: MlDsaSuite,
        issuer_secret_key: &[u8],
        issuer_fingerprint: [u8; 32],
        relay_id: [u8; 32],
        transcript_hash: [u8; 32],
        issued_at: SystemTime,
        expires_at: SystemTime,
        flags: u8,
        rng: &mut R,
    ) -> Result<Self, MintError> {
        let issued_duration = issued_at
            .duration_since(UNIX_EPOCH)
            .map_err(MintError::Clock)?;
        if issued_duration.subsec_nanos() != 0 {
            return Err(MintError::NonCanonicalTimestamp { field: "issued_at" });
        }
        let expires_duration = expires_at
            .duration_since(UNIX_EPOCH)
            .map_err(MintError::Clock)?;
        if expires_duration.subsec_nanos() != 0 {
            return Err(MintError::NonCanonicalTimestamp {
                field: "expires_at",
            });
        }
        let issued_secs = issued_duration.as_secs();
        let expires_secs = expires_duration.as_secs();
        if expires_secs <= issued_secs {
            return Err(MintError::InvalidTemporalBounds);
        }
        if flags & !TOKEN_FLAG_MASK != 0 {
            return Err(MintError::InvalidFlags(flags));
        }
        let issuer_public_key = suite
            .public_key_from_secret_key(issuer_secret_key)
            .map_err(MintError::Signature)?;
        let expected_fingerprint = compute_issuer_fingerprint(&issuer_public_key);
        if issuer_fingerprint != expected_fingerprint {
            return Err(MintError::IssuerFingerprintMismatch {
                expected: expected_fingerprint,
                actual: issuer_fingerprint,
            });
        }
        let mut nonce = Zeroizing::new([0u8; 16]);
        fill_random(rng, "minting admission token nonce", &mut nonce[..])?;
        let body = encode_body(
            flags,
            issued_secs,
            expires_secs,
            &relay_id,
            &transcript_hash,
            &nonce,
            &issuer_fingerprint,
        );
        let signature = sign_mldsa_from_os(suite, issuer_secret_key, &[], &body[..])
            .map_err(MintError::Signature)?
            .into_bytes();
        Ok(Self {
            flags,
            issued_at: issued_secs,
            expires_at: expires_secs,
            relay_id,
            transcript_hash,
            nonce: *nonce,
            issuer_fingerprint,
            signature,
        })
    }
    fn body_bytes(&self) -> TokenSigningBody {
        encode_body(
            self.flags,
            self.issued_at,
            self.expires_at,
            &self.relay_id,
            &self.transcript_hash,
            &self.nonce,
            &self.issuer_fingerprint,
        )
    }
}
fn read_token_field<const N: usize>(
    bytes: &[u8],
    cursor: &mut usize,
) -> Result<[u8; N], DecodeError> {
    let expected = cursor.checked_add(N).ok_or(DecodeError::Truncated {
        expected: usize::MAX,
        actual: bytes.len(),
    })?;
    if expected > bytes.len() {
        return Err(DecodeError::Truncated {
            expected,
            actual: bytes.len(),
        });
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes[*cursor..expected]);
    *cursor = expected;
    Ok(out)
}
fn read_token_signature(
    bytes: &[u8],
    cursor: &mut usize,
    len: usize,
) -> Result<Vec<u8>, DecodeError> {
    let start = *cursor;
    let actual = bytes.len().saturating_sub(start);
    let end = start.checked_add(len).ok_or(DecodeError::SignatureLength {
        expected: len,
        actual,
    })?;
    if end != bytes.len() {
        return Err(DecodeError::SignatureLength {
            expected: len,
            actual,
        });
    }
    let signature = bytes.get(start..end).ok_or(DecodeError::SignatureLength {
        expected: len,
        actual,
    })?;
    *cursor = end;
    Ok(signature.to_vec())
}
/// Admission token verifier configured with an issuer key and replay store.
#[derive(Clone)]
pub struct AdmissionTokenVerifier {
    issuer_key: Arc<MlDsaPreparedVerifyingKey>,
    issuer_fingerprint: [u8; 32],
    max_ttl: Duration,
    clock_skew: Duration,
    replay_store: Arc<Mutex<dyn TokenStore + Send>>,
    pending_replays: Arc<Mutex<HashSet<[u8; 32]>>>,
}
impl fmt::Debug for AdmissionTokenVerifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AdmissionTokenVerifier")
            .field("max_ttl", &self.max_ttl)
            .field("clock_skew", &self.clock_skew)
            .finish_non_exhaustive()
    }
}
impl AdmissionTokenVerifier {
    /// Construct a new verifier with mandatory single-use replay protection.
    ///
    /// # Errors
    /// Returns [`VerifierConfigError`] if the configured issuer public key does
    /// not match the selected ML-DSA suite.
    pub fn try_new(
        suite: MlDsaSuite,
        public_key: Vec<u8>,
        max_ttl: Duration,
        clock_skew: Duration,
        replay_store: Arc<Mutex<dyn TokenStore + Send>>,
    ) -> Result<Self, VerifierConfigError> {
        let issuer_key = MlDsaPreparedVerifyingKey::new(suite, &public_key)
            .map_err(VerifierConfigError::PublicKey)?;
        let issuer_fingerprint = compute_issuer_fingerprint(&public_key);
        Ok(Self {
            issuer_key: Arc::new(issuer_key),
            issuer_fingerprint,
            max_ttl,
            clock_skew,
            replay_store,
            pending_replays: Arc::new(Mutex::new(HashSet::new())),
        })
    }
    /// Fingerprint associated with the issuer public key.
    #[must_use]
    pub fn issuer_fingerprint(&self) -> &[u8; 32] {
        &self.issuer_fingerprint
    }
    /// Verify and consume a token against the relay identifier and transcript hash.
    ///
    /// Successful verification records the token in the required replay store,
    /// so every later presentation is rejected as [`VerifyError::Replay`].
    ///
    /// # Errors
    /// Returns [`VerifyError`] if the token fails any validation step.
    pub fn verify(
        &self,
        token: &AdmissionToken,
        relay_id: &[u8; 32],
        transcript_hash: &[u8; 32],
        now: SystemTime,
    ) -> Result<(), VerifyError> {
        if token.issuer_fingerprint != self.issuer_fingerprint {
            return Err(VerifyError::IssuerMismatch(token.issuer_fingerprint));
        }
        if token.relay_id != *relay_id {
            return Err(VerifyError::RelayMismatch);
        }
        if token.transcript_hash != *transcript_hash {
            return Err(VerifyError::TranscriptMismatch);
        }
        if token.expires_at <= token.issued_at {
            return Err(VerifyError::InvalidTemporalBounds);
        }
        let now_secs = now
            .duration_since(UNIX_EPOCH)
            .map_err(VerifyError::Clock)?
            .as_secs();
        if now_secs.saturating_add(self.clock_skew.as_secs()) < token.issued_at {
            return Err(VerifyError::NotYetValid {
                issued_at: token.issued_at,
                now: now_secs,
            });
        }
        if now_secs.saturating_sub(self.clock_skew.as_secs()) >= token.expires_at {
            return Err(VerifyError::Expired {
                expires_at: token.expires_at,
                now: now_secs,
            });
        }
        let ttl_secs = token.expires_at.saturating_sub(token.issued_at);
        if ttl_secs > self.max_ttl.as_secs() {
            return Err(VerifyError::TtlExceeded {
                ttl: Duration::from_secs(ttl_secs),
                max: self.max_ttl,
            });
        }
        let reservation_id = self.reserve_replay(token, now)?;
        let body = token.body_bytes();
        if let Err(error) = self.issuer_key.verify(&[], &body, token.signature()) {
            self.release_replay(reservation_id);
            return Err(match error {
                MlDsaError::InertKeyMaterial { .. } => VerifyError::InertSignature,
                other => VerifyError::Signature(other),
            });
        }
        let consumed = self.consume_replay(token, reservation_id, now);
        if consumed.is_err() {
            self.release_replay(reservation_id);
        }
        consumed
    }

    fn reserve_replay(
        &self,
        token: &AdmissionToken,
        now: SystemTime,
    ) -> Result<[u8; 32], VerifyError> {
        let token_id = token.token_id();
        // Check durable state and install the in-process reservation while the
        // store lock is held. This makes concurrent copies share one cheap
        // decision before any ML-DSA work starts.
        let mut store = self
            .replay_store
            .lock()
            .map_err(|_| VerifyError::Store(TokenStoreError::Poisoned))?;
        if store.contains(&token_id, now).map_err(VerifyError::Store)? {
            return Err(VerifyError::Replay(token_id));
        }
        let mut pending = self
            .pending_replays
            .lock()
            .map_err(|_| VerifyError::Store(TokenStoreError::Poisoned))?;
        if pending.contains(&token_id) {
            return Err(VerifyError::Replay(token_id));
        }
        if pending.len() >= TOKEN_STORE_MAX_ENTRIES_V1 {
            return Err(VerifyError::Store(TokenStoreError::InsertFailed {
                status: TokenInsertStatus::Capacity,
            }));
        }
        pending
            .try_reserve(1)
            .map_err(|_| VerifyError::Store(TokenStoreError::Allocation { entries: 1 }))?;
        pending.insert(token_id);
        Ok(token_id)
    }

    fn consume_replay(
        &self,
        token: &AdmissionToken,
        token_id: [u8; 32],
        now: SystemTime,
    ) -> Result<(), VerifyError> {
        let token_expires_at = UNIX_EPOCH
            .checked_add(Duration::from_secs(token.expires_at()))
            .ok_or_else(|| {
                VerifyError::Store(TokenStoreError::Parse(format!(
                    "token expiry timestamp {} overflows system time",
                    token.expires_at()
                )))
            })?;
        // Verification accepts a token until `expires_at + clock_skew`.
        // Keep its single-use marker for that entire acceptance window;
        // pruning it at the nominal expiry would permit a replay during the
        // configured skew allowance.
        let replay_expires_at = token_expires_at
            .checked_add(self.clock_skew)
            .ok_or_else(|| {
                VerifyError::Store(TokenStoreError::Parse(format!(
                    "token replay expiry {} + clock skew {:?} overflows system time",
                    token.expires_at(),
                    self.clock_skew
                )))
            })?;
        let mut store = self
            .replay_store
            .lock()
            .map_err(|_| VerifyError::Store(TokenStoreError::Poisoned))?;
        let outcome = store
            .insert(token_id, replay_expires_at, now)
            .map_err(VerifyError::Store)?;
        match outcome.status {
            TokenInsertStatus::Accepted => {
                self.release_replay(token_id);
                Ok(())
            }
            TokenInsertStatus::Duplicate => Err(VerifyError::Replay(token_id)),
            TokenInsertStatus::Expired
            | TokenInsertStatus::TtlExceeded
            | TokenInsertStatus::Capacity => {
                Err(VerifyError::Store(TokenStoreError::InsertFailed {
                    status: outcome.status,
                }))
            }
        }
    }

    fn release_replay(&self, token_id: [u8; 32]) {
        if let Ok(mut pending) = self.pending_replays.lock() {
            pending.remove(&token_id);
        }
    }
}
/// Errors surfaced while constructing an admission-token verifier.
#[derive(Debug, Error)]
pub enum VerifierConfigError {
    /// The configured issuer public key does not match the selected suite.
    #[error("admission token issuer public key is invalid: {0}")]
    PublicKey(MlDsaError),
}
/// Compute the canonical issuer fingerprint from a public key.
#[must_use]
pub fn compute_issuer_fingerprint(public_key: &[u8]) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(ISSUER_DOMAIN);
    hasher.update(public_key);
    hasher.finalize().into()
}
/// Policy for admission token stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenStoreLimits {
    /// Maximum number of active entries to keep.
    ///
    /// Once capacity is reached, new tokens are rejected until existing
    /// records expire. Active replay records are never evicted.
    pub max_entries: usize,
    /// Maximum allowed time-to-live for a token relative to insertion.
    pub max_ttl: Duration,
}
impl TokenStoreLimits {
    /// Create new limits, rejecting zero or excessive capacity.
    ///
    /// # Errors
    /// Returns [`TokenStoreError::CapacityZero`] when `max_entries` is zero,
    /// [`TokenStoreError::CapacityTooLarge`] above the first-release ceiling,
    /// or [`TokenStoreError::TtlZero`] when `max_ttl` is zero.
    pub fn new(max_entries: usize, max_ttl: Duration) -> Result<Self, TokenStoreError> {
        if max_entries == 0 {
            return Err(TokenStoreError::CapacityZero);
        }
        if max_entries > TOKEN_STORE_MAX_ENTRIES_V1 {
            return Err(TokenStoreError::CapacityTooLarge {
                requested: max_entries,
                limit: TOKEN_STORE_MAX_ENTRIES_V1,
            });
        }
        if max_ttl.is_zero() {
            return Err(TokenStoreError::TtlZero);
        }
        Ok(Self {
            max_entries,
            max_ttl,
        })
    }
    fn max_snapshot_bytes(self) -> usize {
        self.max_entries
            .checked_mul(TOKEN_STORE_SNAPSHOT_ENTRY_LIMIT_BYTES)
            .and_then(|bytes| bytes.checked_add(TOKEN_STORE_SNAPSHOT_BASE_LIMIT_BYTES))
            .expect("hard-bounded token-store capacity fits snapshot envelope")
    }
    fn decode_limits(self) -> DecodeLimits {
        let max_snapshot_bytes = self.max_snapshot_bytes();
        DecodeLimits::new(
            TOKEN_STORE_MAX_ENTRIES_V1,
            max_snapshot_bytes,
            TOKEN_STORE_MAX_ENTRIES_V1.saturating_add(4),
            max_snapshot_bytes.saturating_mul(2),
            TOKEN_STORE_SNAPSHOT_DECODE_MAX_NESTING_DEPTH_V1,
        )
    }
}
/// Outcome when inserting a token into the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenInsertStatus {
    /// Token was inserted successfully.
    Accepted,
    /// Token already existed in the store.
    Duplicate,
    /// Token expired before insertion.
    Expired,
    /// Token TTL exceeded the configured maximum.
    TtlExceeded,
    /// Token could not be inserted because all replay slots contain active records.
    Capacity,
}
/// Result of an insertion attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenInsertOutcome {
    /// Final status for the insertion attempt.
    pub status: TokenInsertStatus,
}
impl TokenInsertOutcome {
    const fn accepted() -> Self {
        Self {
            status: TokenInsertStatus::Accepted,
        }
    }
    const fn rejected(status: TokenInsertStatus) -> Self {
        Self { status }
    }
}
/// Errors emitted by token store implementations.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum TokenStoreError {
    /// Store was configured with zero capacity.
    #[error("token store capacity must be greater than zero")]
    CapacityZero,
    /// Store capacity exceeds the first-release hard ceiling.
    #[error("token store capacity {requested} exceeds first-release limit {limit}")]
    CapacityTooLarge {
        /// Requested entry count.
        requested: usize,
        /// First-release entry ceiling.
        limit: usize,
    },
    /// Store was configured with a zero TTL.
    #[error("token store max_ttl must be greater than zero")]
    TtlZero,
    /// A bounded collection could not reserve its configured capacity.
    #[error("token store allocation failed while reserving {entries} entries")]
    Allocation {
        /// Number of entries requested from the allocator.
        entries: usize,
    },
    /// Persistent replay paths must identify a concrete file.
    #[error("token replay store path must not be empty")]
    PathEmpty,
    /// Store rejected an insertion attempt.
    #[error("token store insertion failed: {status:?}")]
    InsertFailed {
        /// Final status reported by the store.
        status: TokenInsertStatus,
    },
    /// Mutex guarding the store was poisoned.
    #[error("token store is poisoned")]
    Poisoned,
    /// Store encountered an IO error.
    #[error("token store io error: {0}")]
    Io(String),
    /// Store encountered malformed persisted data.
    #[error("token store parse error: {0}")]
    Parse(String),
}
/// Admission token store interface used to enforce replay/TTL policies.
pub trait TokenStore: std::fmt::Debug + Send {
    /// Insert a token by id with its expiry, returning the outcome of the operation.
    ///
    /// # Errors
    /// Returns [`TokenStoreError`] if the store cannot record the token (for example,
    /// due to persistence errors).
    fn insert(
        &mut self,
        token_id: [u8; 32],
        expires_at: SystemTime,
        now: SystemTime,
    ) -> Result<TokenInsertOutcome, TokenStoreError>;
    /// Check if the store currently contains a non-expired token id.
    ///
    /// # Errors
    /// Returns [`TokenStoreError`] on lost custody or failed persistence.
    fn contains(&mut self, token_id: &[u8; 32], now: SystemTime) -> Result<bool, TokenStoreError>;
    /// Number of non-expired entries tracked by the store.
    ///
    /// # Errors
    /// Returns [`TokenStoreError`] on lost custody or failed persistence.
    fn len(&mut self, now: SystemTime) -> Result<usize, TokenStoreError>;
    /// Purge expired entries and return the number removed.
    ///
    /// # Errors
    /// Returns [`TokenStoreError`] on lost custody or failed persistence.
    fn purge_expired(&mut self, now: SystemTime) -> Result<usize, TokenStoreError>;
}
#[derive(Clone)]
struct TokenRecord {
    expires_at: SystemTime,
}
#[derive(NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::soranet::token::TokenStoreEntry")]
struct TokenStoreEntry {
    id: [u8; 32],
    expires_at_secs: u64,
    expires_at_nanos: u32,
}
#[derive(NoritoSerialize, NoritoDeserialize)]
#[norito(decode_from_slice)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::soranet::token::TokenStoreSnapshot")]
struct TokenStoreSnapshot {
    version: u8,
    high_watermark_secs: u64,
    high_watermark_nanos: u32,
    entries: Vec<TokenStoreEntry>,
}
/// In-memory implementation of a bounded admission token store.
///
/// Tokens that are expired at the time of insertion are rejected. When the
/// store reaches capacity, inserts fail closed with `Capacity`; an active
/// replay record is never discarded to admit a newer token. Every operation
/// advances an in-memory monotonic wall-clock high-water mark, so a clock
/// rollback cannot reactivate an expired record.
pub struct InMemoryTokenStore {
    limits: TokenStoreLimits,
    high_watermark: SystemTime,
    records: HashMap<[u8; 32], TokenRecord>,
}
impl fmt::Debug for InMemoryTokenStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InMemoryTokenStore")
            .field("capacity", &self.limits.max_entries)
            .field("records", &self.records.len())
            .finish_non_exhaustive()
    }
}
impl InMemoryTokenStore {
    /// Create a new store with validated limits.
    ///
    /// # Errors
    /// Returns [`TokenStoreError`] when a limit is zero or exceeds the first-release ceiling.
    pub fn new(limits: TokenStoreLimits) -> Result<Self, TokenStoreError> {
        Ok(Self {
            limits: TokenStoreLimits::new(limits.max_entries, limits.max_ttl)?,
            high_watermark: UNIX_EPOCH,
            records: HashMap::new(),
        })
    }
    fn observe_now(&mut self, now: SystemTime) -> SystemTime {
        self.high_watermark = self.high_watermark.max(now);
        self.high_watermark
    }
    fn prune_expired(&mut self, now: SystemTime) {
        self.records
            .retain(|_, record| !is_expired(record.expires_at, now));
    }
}
impl TokenStore for InMemoryTokenStore {
    fn insert(
        &mut self,
        token_id: [u8; 32],
        expires_at: SystemTime,
        now: SystemTime,
    ) -> Result<TokenInsertOutcome, TokenStoreError> {
        let effective_now = self.observe_now(now);
        self.prune_expired(effective_now);
        if is_expired(expires_at, effective_now) {
            return Ok(TokenInsertOutcome::rejected(TokenInsertStatus::Expired));
        }
        if exceeds_ttl(expires_at, effective_now, self.limits.max_ttl) {
            return Ok(TokenInsertOutcome::rejected(TokenInsertStatus::TtlExceeded));
        }
        if self.records.contains_key(&token_id) {
            return Ok(TokenInsertOutcome::rejected(TokenInsertStatus::Duplicate));
        }
        if self.records.len() >= self.limits.max_entries {
            return Ok(TokenInsertOutcome::rejected(TokenInsertStatus::Capacity));
        }
        self.records
            .try_reserve(1)
            .map_err(|_| TokenStoreError::Allocation { entries: 1 })?;
        self.records.insert(token_id, TokenRecord { expires_at });
        Ok(TokenInsertOutcome::accepted())
    }
    fn contains(&mut self, token_id: &[u8; 32], now: SystemTime) -> Result<bool, TokenStoreError> {
        let effective_now = self.observe_now(now);
        Ok(self
            .records
            .get(token_id)
            .is_some_and(|record| !is_expired(record.expires_at, effective_now)))
    }
    fn len(&mut self, now: SystemTime) -> Result<usize, TokenStoreError> {
        let effective_now = self.observe_now(now);
        Ok(self
            .records
            .values()
            .filter(|record| !is_expired(record.expires_at, effective_now))
            .count())
    }
    fn purge_expired(&mut self, now: SystemTime) -> Result<usize, TokenStoreError> {
        let effective_now = self.observe_now(now);
        let before = self.records.len();
        self.prune_expired(effective_now);
        Ok(before.saturating_sub(self.records.len()))
    }
}
/// Persistent admission token store backed by a Norito snapshot.
///
/// The store prunes expired entries on load and before every insert. Active records that violate
/// the configured TTL or capacity make loading fail closed. Inserts never evict an active record. A
/// process-lifetime sidecar lock prevents concurrent writers from forking replay history. Mutating
/// operations and rejected insertion decisions durably advance a monotonic clock high-water mark.
/// Read-only queries retain expired records and do not write merely because wall time advanced;
/// after clock rollback, a retained record becomes active again and therefore fails closed.
/// A detected loss of lock custody disables reads and writes until the store is reopened.
pub struct PersistentTokenStore {
    limits: TokenStoreLimits,
    high_watermark: SystemTime,
    records: HashMap<[u8; 32], TokenRecord>,
    dirty: bool,
    ledger_lock: ExclusiveLedgerLock,
}
impl fmt::Debug for PersistentTokenStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PersistentTokenStore")
            .field("capacity", &self.limits.max_entries)
            .field("records", &self.records.len())
            .finish_non_exhaustive()
    }
}
impl PersistentTokenStore {
    /// Load or create a persistent token store at `path`.
    ///
    /// The path must be absolute and its parent chain must be custodied by the
    /// process owner or root; snapshots and sidecar locks are owner-private.
    /// Unix enforces owner/mode custody. Windows retains NTFS originals with a private DACL.
    ///
    /// # Errors
    /// Returns [`TokenStoreError`] if the snapshot cannot be read or parsed or if the
    /// backing path cannot be safely custodied or created.
    pub fn load(
        path: impl Into<PathBuf>,
        limits: TokenStoreLimits,
        now: SystemTime,
    ) -> Result<Self, TokenStoreError> {
        let limits = TokenStoreLimits::new(limits.max_entries, limits.max_ttl)?;
        let path = path.into();
        if path.as_os_str().is_empty() {
            return Err(TokenStoreError::PathEmpty);
        }
        let ledger_lock = ExclusiveLedgerLock::acquire(&path)
            .map_err(|err| TokenStoreError::Io(err.to_string()))?;
        let mut store = Self {
            limits,
            high_watermark: now.max(UNIX_EPOCH),
            records: HashMap::new(),
            dirty: true,
            ledger_lock,
        };
        store.load_from_disk(now)?;
        Ok(store)
    }
    /// How far the latest time that this store has seen lies ahead of `now`.
    ///
    /// The store never goes back in time, because it may have forgotten what expired until then. It
    /// therefore refuses every token that expires before that time.
    #[must_use]
    pub fn clock_lead(&self, now: SystemTime) -> Duration {
        self.high_watermark.duration_since(now).unwrap_or_default()
    }
    fn load_from_disk(&mut self, now: SystemTime) -> Result<(), TokenStoreError> {
        let bytes = match read_optional_bounded_regular_file(
            self.ledger_lock.custody(),
            self.limits.max_snapshot_bytes(),
            "token replay snapshot",
        ) {
            Ok(Some(bytes)) => bytes,
            // Materialise the empty ledger immediately so startup validates
            // that replay state is actually durable before serving clients.
            Ok(None) => return self.persist(),
            Err(err) => return Err(TokenStoreError::Io(err.to_string())),
        };
        if bytes.is_empty() {
            return Err(TokenStoreError::Parse(
                "token replay snapshot is empty".to_string(),
            ));
        }
        let snapshot: TokenStoreSnapshot =
            decode_canonical_with_limits(&bytes, self.limits.decode_limits()).map_err(
                |decode_err| TokenStoreError::Parse(format!("norito decode failed: {decode_err}")),
            )?;
        drop(bytes);
        if snapshot.version != TOKEN_STORE_SNAPSHOT_VERSION_V1 {
            return Err(TokenStoreError::Parse(format!(
                "unsupported token replay snapshot version {}",
                snapshot.version
            )));
        }
        let persisted_high_watermark = decode_token_store_timestamp(
            snapshot.high_watermark_secs,
            snapshot.high_watermark_nanos,
            "token replay high-water timestamp",
        )?;
        self.high_watermark = self.high_watermark.max(persisted_high_watermark);
        self.ingest_snapshot(snapshot, now)?;
        let effective_now = self.observe_now(now);
        self.prune_expired(effective_now);
        self.persist()
    }
    fn ingest_snapshot(
        &mut self,
        snapshot: TokenStoreSnapshot,
        now: SystemTime,
    ) -> Result<(), TokenStoreError> {
        let effective_now = self.effective_now(now);
        if snapshot.entries.len() > self.limits.max_entries {
            return Err(TokenStoreError::Parse(
                "token replay snapshot exceeds capacity".to_string(),
            ));
        }
        if snapshot
            .entries
            .windows(2)
            .any(|pair| token_store_entry_order(&pair[0], &pair[1]) != std::cmp::Ordering::Less)
        {
            return Err(TokenStoreError::Parse(
                "token replay snapshot entries are not in strict canonical order".to_string(),
            ));
        }
        self.records
            .try_reserve(snapshot.entries.len())
            .map_err(|_| TokenStoreError::Allocation {
                entries: snapshot.entries.len(),
            })?;
        for entry in snapshot.entries {
            let expires_at = decode_token_store_timestamp(
                entry.expires_at_secs,
                entry.expires_at_nanos,
                "token expiry timestamp",
            )?;
            if self
                .records
                .insert(entry.id, TokenRecord { expires_at })
                .is_some()
            {
                return Err(TokenStoreError::Parse(
                    "duplicate token id in snapshot".to_string(),
                ));
            }
            if !is_expired(expires_at, effective_now)
                && exceeds_ttl(expires_at, effective_now, self.limits.max_ttl)
            {
                return Err(TokenStoreError::Parse(format!(
                    "active token expiry exceeds configured max_ttl of {:?}",
                    self.limits.max_ttl
                )));
            }
        }
        self.prune_expired(effective_now);
        Ok(())
    }
    fn prune_expired(&mut self, now: SystemTime) {
        let previous_len = self.records.len();
        self.records
            .retain(|_, record| !is_expired(record.expires_at, now));
        self.dirty |= self.records.len() != previous_len;
    }
    fn effective_now(&self, now: SystemTime) -> SystemTime {
        self.high_watermark.max(now)
    }
    fn observe_now(&mut self, now: SystemTime) -> SystemTime {
        if now > self.high_watermark {
            self.high_watermark = now;
            self.dirty = true;
        }
        self.high_watermark
    }
    fn require_owned(&mut self) -> Result<(), TokenStoreError> {
        self.ledger_lock
            .require_owned()
            .map_err(|err| TokenStoreError::Io(err.to_string()))
    }
    fn effective_now_for_read(&mut self, now: SystemTime) -> Result<SystemTime, TokenStoreError> {
        self.require_owned()?;
        // Read-only observations never prune records or advance the durable
        // clock. Retaining an entry makes a later clock rollback stricter: the
        // entry becomes active again. A dirty mutation is different; no later
        // successful decision may escape until its full snapshot is durable.
        if self.dirty {
            self.persist()?;
        }
        Ok(self.high_watermark.max(now))
    }
    fn persist(&mut self) -> Result<(), TokenStoreError> {
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(self.records.len())
            .map_err(|_| TokenStoreError::Allocation {
                entries: self.records.len(),
            })?;
        for (id, record) in &self.records {
            let (expires_at_secs, expires_at_nanos) =
                encode_token_store_timestamp(record.expires_at, "token expiry timestamp")?;
            entries.push(TokenStoreEntry {
                id: *id,
                expires_at_secs,
                expires_at_nanos,
            });
        }
        entries.sort_by(token_store_entry_order);
        let (high_watermark_secs, high_watermark_nanos) =
            encode_token_store_timestamp(self.high_watermark, "token replay high-water timestamp")?;
        let snapshot = TokenStoreSnapshot {
            version: TOKEN_STORE_SNAPSHOT_VERSION_V1,
            high_watermark_secs,
            high_watermark_nanos,
            entries,
        };
        let tmp = create_temporary_direct_regular_file(
            self.ledger_lock.custody(),
            "temporary token replay snapshot",
        )
        .map_err(|err| TokenStoreError::Io(err.to_string()))?;
        let mut bounded = BoundedWriter::new(
            tmp,
            self.limits.max_snapshot_bytes(),
            "token replay snapshot",
        );
        norito::core::write_canonical_to_writer(&snapshot, &mut bounded)
            .map_err(|err| TokenStoreError::Io(err.to_string()))?;
        let tmp = bounded.into_inner();
        tmp.as_file()
            .sync_all()
            .map_err(|err| TokenStoreError::Io(err.to_string()))?;
        self.ledger_lock
            .publish(tmp, "token replay snapshot")
            .map_err(|err| TokenStoreError::Io(err.to_string()))?;
        self.dirty = false;
        Ok(())
    }
}
impl TokenStore for PersistentTokenStore {
    fn insert(
        &mut self,
        token_id: [u8; 32],
        expires_at: SystemTime,
        now: SystemTime,
    ) -> Result<TokenInsertOutcome, TokenStoreError> {
        self.require_owned()?;
        let effective_now = self.observe_now(now);
        self.prune_expired(effective_now);
        if is_expired(expires_at, effective_now) {
            if self.dirty {
                self.persist()?;
            }
            return Ok(TokenInsertOutcome::rejected(TokenInsertStatus::Expired));
        }
        if exceeds_ttl(expires_at, effective_now, self.limits.max_ttl) {
            if self.dirty {
                self.persist()?;
            }
            return Ok(TokenInsertOutcome::rejected(TokenInsertStatus::TtlExceeded));
        }
        if self.records.contains_key(&token_id) {
            if self.dirty {
                self.persist()?;
            }
            return Ok(TokenInsertOutcome::rejected(TokenInsertStatus::Duplicate));
        }
        if self.records.len() >= self.limits.max_entries {
            if self.dirty {
                self.persist()?;
            }
            return Ok(TokenInsertOutcome::rejected(TokenInsertStatus::Capacity));
        }
        if self.records.try_reserve(1).is_err() {
            if self.dirty {
                self.persist()?;
            }
            return Err(TokenStoreError::Allocation { entries: 1 });
        }
        self.records.insert(token_id, TokenRecord { expires_at });
        self.dirty = true;
        self.persist()?;
        Ok(TokenInsertOutcome::accepted())
    }
    fn contains(&mut self, token_id: &[u8; 32], now: SystemTime) -> Result<bool, TokenStoreError> {
        let effective_now = self.effective_now_for_read(now)?;
        Ok(self
            .records
            .get(token_id)
            .is_some_and(|record| !is_expired(record.expires_at, effective_now)))
    }
    fn len(&mut self, now: SystemTime) -> Result<usize, TokenStoreError> {
        let effective_now = self.effective_now_for_read(now)?;
        Ok(self
            .records
            .values()
            .filter(|record| !is_expired(record.expires_at, effective_now))
            .count())
    }
    fn purge_expired(&mut self, now: SystemTime) -> Result<usize, TokenStoreError> {
        self.require_owned()?;
        let before = self.records.len();
        let effective_now = self.observe_now(now);
        self.prune_expired(effective_now);
        let removed = before.saturating_sub(self.records.len());
        if self.dirty {
            self.persist()?;
        }
        Ok(removed)
    }
}
fn token_store_entry_order(left: &TokenStoreEntry, right: &TokenStoreEntry) -> std::cmp::Ordering {
    left.expires_at_secs
        .cmp(&right.expires_at_secs)
        .then_with(|| left.expires_at_nanos.cmp(&right.expires_at_nanos))
        .then_with(|| left.id.cmp(&right.id))
}
fn decode_token_store_timestamp(
    seconds: u64,
    nanos: u32,
    label: &str,
) -> Result<SystemTime, TokenStoreError> {
    if nanos >= 1_000_000_000 {
        return Err(TokenStoreError::Parse(format!(
            "{label} has noncanonical nanoseconds {nanos}"
        )));
    }
    UNIX_EPOCH
        .checked_add(Duration::new(seconds, nanos))
        .ok_or_else(|| TokenStoreError::Parse(format!("{label} overflows system time")))
}
fn encode_token_store_timestamp(
    timestamp: SystemTime,
    label: &str,
) -> Result<(u64, u32), TokenStoreError> {
    let duration = timestamp
        .duration_since(UNIX_EPOCH)
        .map_err(|_| TokenStoreError::Parse(format!("{label} predates the Unix epoch")))?;
    Ok((duration.as_secs(), duration.subsec_nanos()))
}
fn is_expired(expires_at: SystemTime, now: SystemTime) -> bool {
    expires_at <= now
}
fn exceeds_ttl(expires_at: SystemTime, now: SystemTime, max_ttl: Duration) -> bool {
    expires_at
        .duration_since(now)
        .map_or(true, |delta| delta > max_ttl)
}
fn encode_body(
    flags: u8,
    issued_at: u64,
    expires_at: u64,
    relay_id: &[u8; 32],
    transcript_hash: &[u8; 32],
    nonce: &[u8; 16],
    issuer_fingerprint: &[u8; 32],
) -> TokenSigningBody {
    let mut body = TokenSigningBody([0u8; SIGNING_BODY_LEN]);
    let mut cursor = 0;
    body.0[cursor..cursor + BODY_DOMAIN.len()].copy_from_slice(BODY_DOMAIN);
    cursor += BODY_DOMAIN.len();
    body.0[cursor] = flags;
    cursor += 1;
    body.0[cursor..cursor + 8].copy_from_slice(&issued_at.to_be_bytes());
    cursor += 8;
    body.0[cursor..cursor + 8].copy_from_slice(&expires_at.to_be_bytes());
    cursor += 8;
    body.0[cursor..cursor + relay_id.len()].copy_from_slice(relay_id);
    cursor += relay_id.len();
    body.0[cursor..cursor + transcript_hash.len()].copy_from_slice(transcript_hash);
    cursor += transcript_hash.len();
    body.0[cursor..cursor + nonce.len()].copy_from_slice(nonce);
    cursor += nonce.len();
    body.0[cursor..cursor + issuer_fingerprint.len()].copy_from_slice(issuer_fingerprint);
    cursor += issuer_fingerprint.len();
    debug_assert_eq!(cursor, SIGNING_BODY_LEN);
    body
}
fn unix_time_from_secs(secs: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}
fn fill_random<R: TryCryptoRng>(
    rng: &mut R,
    operation: &'static str,
    dest: &mut [u8],
) -> Result<(), MintError> {
    rng.try_fill_bytes(dest)
        .map_err(|err| MintError::RandomBytes {
            operation,
            message: err.to_string(),
        })?;
    if dest.iter().all(|&byte| byte == 0) {
        return Err(MintError::RandomBytes {
            operation,
            message: "rng returned all-zero material".to_owned(),
        });
    }
    if dest.len() > 1 && dest.iter().all(|&byte| byte == dest[0]) {
        return Err(MintError::RandomBytes {
            operation,
            message: "rng returned all-identical-byte material".to_owned(),
        });
    }
    Ok(())
}
/// Errors surfaced while decoding a token frame.
#[derive(Debug, Error, PartialEq, Eq, Copy, Clone)]
pub enum DecodeError {
    /// Token magic prefix did not match `SNTK`.
    #[error("token magic mismatch")]
    BadMagic,
    /// Unsupported token version.
    #[error("unsupported token version {0}")]
    UnsupportedVersion(u8),
    /// Frame was shorter than the minimum length.
    #[error("token truncated (expected at least {expected} bytes, got {actual})")]
    Truncated {
        /// Expected minimum frame length in bytes.
        expected: usize,
        /// Actual frame length observed during decoding.
        actual: usize,
    },
    /// Signature length prefix did not match the remaining payload.
    #[error("signature length mismatch (expected {expected} bytes, got {actual})")]
    SignatureLength {
        /// Declared signature length in bytes.
        expected: usize,
        /// Remaining payload length following the prefix.
        actual: usize,
    },
    /// Flags contained undefined bits.
    #[error("token flags contain unknown bits ({0:#04x})")]
    InvalidFlags(u8),
    /// `issued_at` was not earlier than `expires_at`.
    #[error("token issued_at must be earlier than expires_at")]
    InvalidTemporalBounds,
    /// Timestamp could not be represented as `SystemTime`.
    #[error("{field} timestamp {value} is out of range for system time")]
    TimestampOutOfRange {
        /// Timestamp field name.
        field: &'static str,
        /// UNIX-second timestamp carried by the frame.
        value: u64,
    },
    /// Signature bytes were empty or an inert all-zero placeholder.
    #[error("admission token signature material must not be empty or all zero")]
    InertSignature,
}
/// Errors surfaced while serializing token frames.
#[derive(Debug, Error, PartialEq, Eq, Copy, Clone)]
pub enum EncodeError {
    /// Signature bytes exceeded the v1 length prefix range.
    #[error("signature too long to encode: max {max} bytes, got {actual}")]
    SignatureTooLong {
        /// Maximum signature size encodable by the v1 frame.
        max: usize,
        /// Actual signature size observed.
        actual: usize,
    },
}
/// Errors raised while minting a token.
#[derive(Debug, Error)]
pub enum MintError {
    /// System clock not available.
    #[error("system clock error: {0}")]
    Clock(#[from] std::time::SystemTimeError),
    /// Token v1 timestamps must be exact whole Unix seconds.
    #[error("{field} must have whole-second precision for admission token v1")]
    NonCanonicalTimestamp {
        /// Timestamp field that contained a subsecond component.
        field: &'static str,
    },
    /// `expires_at` was not greater than `issued_at`.
    #[error("token expires_at must be greater than issued_at")]
    InvalidTemporalBounds,
    /// Flags contained undefined bits.
    #[error("token flags contain unknown bits ({0:#04x})")]
    InvalidFlags(u8),
    /// Random byte generation failed while minting the token.
    #[error("random byte generation failed while {operation}: {message}")]
    RandomBytes {
        /// Operation that requested random bytes.
        operation: &'static str,
        /// Underlying RNG error message.
        message: String,
    },
    /// Provided issuer fingerprint does not match the ML-DSA signing key.
    #[error("admission token issuer fingerprint does not match signing key")]
    IssuerFingerprintMismatch {
        /// Fingerprint derived from the public key embedded in the signing secret.
        expected: [u8; 32],
        /// Fingerprint supplied by the caller.
        actual: [u8; 32],
    },
    /// ML-DSA signing or secret-key validation failure.
    #[error("ml-dsa signing failed: {0}")]
    Signature(MlDsaError),
}
/// Errors raised while verifying a token.
#[derive(Error)]
pub enum VerifyError {
    /// Token issuer fingerprint did not match the configured public key.
    #[error("token issuer fingerprint mismatch")]
    IssuerMismatch([u8; 32]),
    /// Relay identifier embedded in the token does not match the local relay.
    #[error("token relay id mismatch")]
    RelayMismatch,
    /// Token transcript hash did not match the handshake transcript.
    #[error("token transcript hash mismatch")]
    TranscriptMismatch,
    /// Token is not yet valid.
    #[error("token not yet valid (issued_at={issued_at}, now={now})")]
    NotYetValid {
        /// Token issuance timestamp (UTC seconds).
        issued_at: u64,
        /// Current timestamp when verification was attempted.
        now: u64,
    },
    /// Token expired.
    #[error("token expired (expires_at={expires_at}, now={now})")]
    Expired {
        /// Token expiration timestamp (UTC seconds).
        expires_at: u64,
        /// Current timestamp when verification was attempted.
        now: u64,
    },
    /// Token validity window exceeds the configured maximum.
    #[error("token ttl {ttl:?} exceeds configured maximum {max:?}")]
    TtlExceeded {
        /// Token time-to-live derived from the encoded bounds.
        ttl: Duration,
        /// Maximum allowed validity window.
        max: Duration,
    },
    /// Token validity bounds were inverted or zero-length.
    #[error("token expires_at must be greater than issued_at")]
    InvalidTemporalBounds,
    /// Clock error while obtaining the current time.
    #[error("system clock error: {0}")]
    Clock(#[from] std::time::SystemTimeError),
    /// Signature verification failed.
    #[error("ml-dsa verification failed: {0}")]
    Signature(MlDsaError),
    /// Signature material was an inert all-zero placeholder.
    #[error("admission token signature material must not be all zero")]
    InertSignature,
    /// Replay store failure.
    #[error("token replay store error: {0}")]
    Store(TokenStoreError),
    /// Token was already consumed.
    #[error("token replay detected")]
    Replay([u8; 32]),
}
impl fmt::Debug for VerifyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Display omits the token ID and issuer fingerprint carried by these errors.
        fmt::Display::fmt(self, formatter)
    }
}
/// Check whether a frame begins with the token magic prefix.
#[must_use]
pub fn frame_looks_like_token(frame: &[u8]) -> bool {
    frame.len() > TOKEN_MAGIC.len() && &frame[..TOKEN_MAGIC.len()] == TOKEN_MAGIC
}
#[cfg(test)]
mod tests {
    use super::*;
    use rand::{SeedableRng, rngs::StdRng};
    use rand_core::{TryCryptoRng, TryRng};
    use soranet_pq::{MlDsaKeyPair, generate_mldsa_keypair_from_os as generate_mldsa_keypair};
    use tempfile::{TempDir, tempdir};
    const RELAY_ID: [u8; 32] = [0xAB; 32];
    const TRANSCRIPT: [u8; 32] = [0xCD; 32];
    struct MintedTokenFixture {
        suite: MlDsaSuite,
        keypair: MlDsaKeyPair,
        issued: SystemTime,
        token: AdmissionToken,
    }
    impl MintedTokenFixture {
        fn verifier_with_store(
            &self,
            store_ttl_secs: u64,
            max_ttl_secs: u64,
            clock_skew_secs: u64,
        ) -> (AdmissionTokenVerifier, SharedTokenStore) {
            let store = replay_store(store_ttl_secs);
            (
                AdmissionTokenVerifier::try_new(
                    self.suite,
                    self.keypair.public_key().to_vec(),
                    Duration::from_secs(max_ttl_secs),
                    Duration::from_secs(clock_skew_secs),
                    store.clone(),
                )
                .expect("fixture verifier key must match its ML-DSA suite"),
                store,
            )
        }
    }
    type SharedTokenStore = Arc<Mutex<dyn TokenStore + Send>>;
    fn minted_token_with_expectation(
        seed: u64,
        ttl_secs: u64,
        keypair_expectation: &str,
    ) -> MintedTokenFixture {
        let suite = MlDsaSuite::MlDsa44;
        let keypair = generate_mldsa_keypair(suite).expect(keypair_expectation);
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = issued + Duration::from_secs(ttl_secs);
        let mut rng = StdRng::seed_from_u64(seed);
        let token = AdmissionToken::mint(
            suite,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint");
        MintedTokenFixture {
            suite,
            keypair,
            issued,
            token,
        }
    }
    fn replay_store(max_ttl_secs: u64) -> SharedTokenStore {
        let limits = TokenStoreLimits::new(4, Duration::from_secs(max_ttl_secs)).expect("limits");
        Arc::new(Mutex::new(InMemoryTokenStore::new(limits).expect("store")))
    }
    struct PersistentStoreFixture {
        _dir: TempDir,
        path: PathBuf,
        limits: TokenStoreLimits,
        now: SystemTime,
    }
    impl PersistentStoreFixture {
        fn new(capacity: usize, max_ttl_secs: u64, now_secs: u64, filename: &str) -> Self {
            let limits =
                TokenStoreLimits::new(capacity, Duration::from_secs(max_ttl_secs)).expect("limits");
            let now = UNIX_EPOCH + Duration::from_secs(now_secs);
            let dir = tempdir().expect("tempdir");
            let path = dir.path().join(filename);
            Self {
                _dir: dir,
                path,
                limits,
                now,
            }
        }
        fn load(&self) -> Result<PersistentTokenStore, TokenStoreError> {
            PersistentTokenStore::load(&self.path, self.limits, self.now)
        }
        fn write(&self, entries: Vec<TokenStoreEntry>) {
            write_token_store_snapshot(&self.path, entries);
        }
    }
    fn write_token_store_snapshot(path: &std::path::Path, mut entries: Vec<TokenStoreEntry>) {
        entries.sort_by(token_store_entry_order);
        let snapshot = TokenStoreSnapshot {
            version: TOKEN_STORE_SNAPSHOT_VERSION_V1,
            high_watermark_secs: 0,
            high_watermark_nanos: 0,
            entries,
        };
        let content = encode_canonical(&snapshot).expect("encode canonical token-store snapshot");
        write_private_test_file(path, &content);
    }
    use crate::soranet::snapshot_file::write_private_test_file;
    fn assert_mldsa_bad_encoding(err: VerifyError, field: &str, id: &str) {
        match err {
            VerifyError::Signature(MlDsaError::BadEncoding(err)) => {
                assert!(
                    err.to_string().contains(field),
                    "{id}: unexpected error: {err}"
                );
            }
            other => panic!("{id}: expected ML-DSA bad encoding error, got {other:?}"),
        }
    }
    fn assert_mint_mldsa_bad_encoding(err: MintError, field: &str, id: &str) {
        match err {
            MintError::Signature(MlDsaError::BadEncoding(err)) => {
                assert!(
                    err.to_string().contains(field),
                    "{id}: unexpected error: {err}"
                );
            }
            other => panic!("{id}: expected ML-DSA bad encoding error, got {other:?}"),
        }
    }
    fn store_parse_message(error: TokenStoreError, id: &str) -> String {
        match error {
            TokenStoreError::Parse(message) => message,
            other => panic!("{id}: expected parse error, got {other:?}"),
        }
    }
    // typed-matrix-residual:start token-rows
    struct TokenCase(&'static str);
    const TOKEN_CASES: [TokenCase; 22] = [
        TokenCase("decode_rejects_all_zero_signature_material"),
        TokenCase("decode_rejects_unrepresentable_timestamps"),
        TokenCase("verifier_try_new_rejects_invalid_public_key_before_fingerprint"),
        TokenCase("decode_rejects_non_zero_flags"),
        TokenCase("mint_rejects_non_zero_flags"),
        TokenCase("mint_rejects_invalid_secret_key_length_before_backend"),
        TokenCase("mint_rejects_all_zero_secret_key_material_before_backend"),
        TokenCase("mint_rejects_issuer_fingerprint_mismatch_before_rng_or_signing"),
        TokenCase("decode_rejects_zero_ttl"),
        TokenCase("token_store_rejects_expired_and_ttl_overflow"),
        TokenCase("verifier_rejects_replay_with_store"),
        TokenCase("verifier_rejects_invalid_public_key_length_before_backend"),
        TokenCase("verifier_rejects_signature_length_before_replay_store"),
        TokenCase("verifier_rejects_short_all_zero_signature_as_bad_encoding"),
        TokenCase("verifier_rejects_all_zero_signature_before_backend_and_replay_store"),
        TokenCase("persistent_store_rejects_duplicate_token_ids_on_load"),
        TokenCase("persistent_store_rejects_active_snapshot_beyond_ttl"),
        TokenCase("persistent_store_rejects_snapshot_over_capacity"),
        TokenCase("persistent_store_rejects_empty_snapshot"),
        TokenCase("persistent_store_rejects_overflowing_expiry_on_load"),
        TokenCase("persistent_store_rejects_non_norito_snapshot"),
        TokenCase("persistent_store_rejects_concurrent_ledger_owner"),
    ];
    // typed-matrix-residual:end token-rows
    struct FailingTryRng;
    #[derive(Debug)]
    struct FailingTryRngError;
    impl std::error::Error for FailingTryRngError {}
    impl std::fmt::Display for FailingTryRngError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("failing admission token RNG")
        }
    }
    impl TryRng for FailingTryRng {
        type Error = FailingTryRngError;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Err(FailingTryRngError)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Err(FailingTryRngError)
        }
        fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> Result<(), Self::Error> {
            Err(FailingTryRngError)
        }
    }
    impl TryCryptoRng for FailingTryRng {}
    struct FixedTryRng {
        byte: u8,
    }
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
    impl TryCryptoRng for FixedTryRng {}
    #[test]
    fn signing_body_matches_legacy_contiguous_layout() {
        let token = AdmissionToken {
            flags: 0,
            issued_at: 1_700_000_000,
            expires_at: 1_700_000_600,
            relay_id: RELAY_ID,
            transcript_hash: TRANSCRIPT,
            nonce: [0xAB; 16],
            issuer_fingerprint: [0xEF; 32],
            signature: vec![0x55; 128],
        };
        let mut legacy = Vec::with_capacity(BODY_DOMAIN.len() + BODY_LEN);
        legacy.extend_from_slice(BODY_DOMAIN);
        legacy.push(token.flags);
        legacy.extend_from_slice(&token.issued_at.to_be_bytes());
        legacy.extend_from_slice(&token.expires_at.to_be_bytes());
        legacy.extend_from_slice(&token.relay_id);
        legacy.extend_from_slice(&token.transcript_hash);
        legacy.extend_from_slice(&token.nonce);
        legacy.extend_from_slice(&token.issuer_fingerprint);
        assert_eq!(legacy.len(), SIGNING_BODY_LEN);
        let mut body = token.body_bytes();
        assert_eq!(body.as_slice(), legacy.as_slice());
        assert!(std::mem::needs_drop::<TokenSigningBody>());
        assert_eq!(format!("{body:?}"), "TokenSigningBody([REDACTED])");
        let mut legacy_id = Hasher::new();
        legacy_id.update(ID_DOMAIN);
        legacy_id.update(&legacy);
        legacy_id.update(token.signature());
        let expected_id: [u8; 32] = legacy_id.finalize().into();
        assert_eq!(token.token_id(), expected_id);
        body.clear();
        assert!(body.iter().all(|byte| *byte == 0));
    }
    #[test]
    fn minimum_frame_length_counts_the_version_once() {
        assert_eq!(MIN_FRAME_LEN, TOKEN_MAGIC.len() + BODY_LEN + 2);
        let token = AdmissionToken {
            flags: 0,
            issued_at: 1,
            expires_at: 2,
            relay_id: RELAY_ID,
            transcript_hash: TRANSCRIPT,
            nonce: [0xAB; 16],
            issuer_fingerprint: [0xEF; 32],
            signature: Vec::new(),
        };
        let encoded = token.try_encode().expect("encode fixed envelope");
        assert_eq!(encoded.len(), MIN_FRAME_LEN);
        assert_eq!(
            AdmissionToken::decode(&encoded),
            Err(DecodeError::InertSignature),
            "an exact fixed envelope must reach signature validation, not truncate admission"
        );
    }
    #[test]
    fn encode_decode_round_trip() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let mut rng = StdRng::seed_from_u64(0xDEAD_BEEF);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint");
        let encoded = token.encode();
        let decoded = AdmissionToken::decode(&encoded).expect("decode");
        assert_eq!(token.token_id(), decoded.token_id());
        assert_eq!(token.relay_id, decoded.relay_id);
        assert_eq!(token.transcript_hash, decoded.transcript_hash);
    }
    #[test]
    fn admission_token_debug_output_redacts_bearer_material() {
        let token = AdmissionToken {
            flags: 0,
            issued_at: 1,
            expires_at: 2,
            relay_id: [0x11; 32],
            transcript_hash: [0x22; 32],
            nonce: [0x33; 16],
            issuer_fingerprint: [0x44; 32],
            signature: vec![0x55; 4],
        };
        assert_eq!(
            format!("{token:?}"),
            "AdmissionToken { flags: 0, issued_at: 1, expires_at: 2, relay_id: \"[REDACTED]\", transcript_hash: \"[REDACTED]\", nonce: \"[REDACTED]\", issuer_fingerprint: \"[REDACTED]\", signature: \"[REDACTED]\" }"
        );
    }
    #[test]
    #[allow(unsafe_code)]
    fn admission_token_zeroize_clears_all_bearer_fields() {
        assert!(std::mem::needs_drop::<AdmissionToken>());
        let mut signature = Vec::with_capacity(64);
        signature.resize(signature.capacity(), 0x55);
        signature.truncate(4);
        let signature_capacity = signature.capacity();
        let mut token = AdmissionToken {
            flags: u8::MAX,
            issued_at: u64::MAX,
            expires_at: u64::MAX,
            relay_id: [0x11; 32],
            transcript_hash: [0x22; 32],
            nonce: [0x33; 16],
            issuer_fingerprint: [0x44; 32],
            signature,
        };
        token.zeroize_sensitive_fields();
        assert_eq!(token.flags, 0);
        assert_eq!(token.issued_at, 0);
        assert_eq!(token.expires_at, 0);
        assert_eq!(token.relay_id, [0; 32]);
        assert_eq!(token.transcript_hash, [0; 32]);
        assert_eq!(token.nonce, [0; 16]);
        assert_eq!(token.issuer_fingerprint, [0; 32]);
        assert!(token.signature.is_empty());
        assert_eq!(token.signature.capacity(), signature_capacity);
        // SAFETY: `zeroize_sensitive_fields` initializes and wipes every byte
        // through the signature allocation's capacity immediately before
        // clearing its logical length.
        unsafe { token.signature.set_len(signature_capacity) };
        assert!(token.signature.iter().all(|byte| *byte == 0));
        token.signature.clear();
    }
    // typed-matrix-residual:start token-runners
    #[test]
    fn admission_token_decode_matrix() {
        let id = TOKEN_CASES[0].0;
        let mut token = minted_token_with_expectation(
            0xF00D,
            10 * 60,
            "ML-DSA keypair generation should succeed",
        )
        .token;
        token.signature.fill(0);
        let err = AdmissionToken::decode(&token.encode())
            .expect_err("all-zero signature material must fail during decode");
        assert!(matches!(err, DecodeError::InertSignature), "{id}");
        let id = TOKEN_CASES[1].0;
        let issued_overflow = AdmissionToken {
            flags: 0,
            issued_at: u64::MAX - 1,
            expires_at: u64::MAX,
            relay_id: RELAY_ID,
            transcript_hash: TRANSCRIPT,
            nonce: [0xAA; 16],
            issuer_fingerprint: [0xBB; 32],
            signature: vec![0xCC],
        };
        assert!(issued_overflow.checked_issued_at().is_none(), "{id}");
        let err = AdmissionToken::decode(&issued_overflow.encode())
            .expect_err("unrepresentable issued_at should fail closed");
        assert!(
            matches!(
                err,
                DecodeError::TimestampOutOfRange {
                    field: "issued_at",
                    value
                } if value == u64::MAX - 1
            ),
            "{id}"
        );
        let expires_overflow = AdmissionToken {
            flags: 0,
            issued_at: 10,
            expires_at: u64::MAX,
            relay_id: RELAY_ID,
            transcript_hash: TRANSCRIPT,
            nonce: [0xAA; 16],
            issuer_fingerprint: [0xBB; 32],
            signature: vec![0xCC],
        };
        assert!(expires_overflow.checked_expires_at().is_none(), "{id}");
        let err = AdmissionToken::decode(&expires_overflow.encode())
            .expect_err("unrepresentable expires_at should fail closed");
        assert!(
            matches!(
                err,
                DecodeError::TimestampOutOfRange {
                    field: "expires_at",
                    value
                } if value == u64::MAX
            ),
            "{id}"
        );
        let id = TOKEN_CASES[3].0;
        let token =
            minted_token_with_expectation(123, 10 * 60, "ML-DSA keypair generation should succeed")
                .token;
        let mut encoded = token.encode();
        encoded[TOKEN_MAGIC.len() + 1] = 0x01;
        let err = AdmissionToken::decode(&encoded).expect_err("flags must be zero");
        assert!(matches!(err, DecodeError::InvalidFlags(0x01)), "{id}");
        let id = TOKEN_CASES[8].0;
        let token =
            minted_token_with_expectation(456, 10 * 60, "ML-DSA keypair generation should succeed")
                .token;
        let mut encoded = token.encode();
        let issued_range = TOKEN_MAGIC.len() + 2..TOKEN_MAGIC.len() + 10;
        let expires_range = TOKEN_MAGIC.len() + 10..TOKEN_MAGIC.len() + 18;
        let issued = encoded[issued_range.clone()].to_vec();
        encoded[expires_range].copy_from_slice(&issued);
        let err = AdmissionToken::decode(&encoded).expect_err("zero ttl must be rejected");
        assert!(matches!(err, DecodeError::InvalidTemporalBounds), "{id}");
    }
    #[test]
    fn decode_truncated_token_prefixes_fail_closed() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let mut rng = StdRng::seed_from_u64(0xFACE_FEED);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            UNIX_EPOCH + Duration::from_secs(1_700_000_600),
            0,
            &mut rng,
        )
        .expect("mint");
        let encoded = token.encode();
        for len in 0..encoded.len() {
            assert!(
                AdmissionToken::decode(&encoded[..len]).is_err(),
                "truncated prefix of length {len} must fail closed"
            );
        }
    }
    #[test]
    fn token_signature_reader_rejects_mismatch_and_overflow_without_advancing() {
        let mut valid_cursor = 1;
        let signature =
            read_token_signature(&[0xAA, 0xBB, 0xCC], &mut valid_cursor, 2).expect("signature");
        assert_eq!(signature, vec![0xBB, 0xCC]);
        assert_eq!(valid_cursor, 3);
        let mut extra_cursor = 1;
        let err = read_token_signature(&[0xAA, 0xBB, 0xCC], &mut extra_cursor, 1)
            .expect_err("extra tail bytes must fail closed");
        assert!(matches!(
            err,
            DecodeError::SignatureLength {
                expected: 1,
                actual: 2
            }
        ));
        assert_eq!(extra_cursor, 1);
        let mut truncated_cursor = 1;
        let err = read_token_signature(&[0xAA, 0xBB], &mut truncated_cursor, 2)
            .expect_err("truncated tail bytes must fail closed");
        assert!(matches!(
            err,
            DecodeError::SignatureLength {
                expected: 2,
                actual: 1
            }
        ));
        assert_eq!(truncated_cursor, 1);
        let mut overflowed_cursor = usize::MAX;
        let err = read_token_signature(&[], &mut overflowed_cursor, 1)
            .expect_err("overflowed signature cursor must fail closed");
        assert!(matches!(
            err,
            DecodeError::SignatureLength {
                expected: 1,
                actual: 0
            }
        ));
        assert_eq!(overflowed_cursor, usize::MAX);
    }
    #[test]
    fn try_encode_rejects_oversized_direct_signature_without_panic() {
        let token = AdmissionToken {
            flags: 0,
            issued_at: 10,
            expires_at: 20,
            relay_id: RELAY_ID,
            transcript_hash: TRANSCRIPT,
            nonce: [0xAA; 16],
            issuer_fingerprint: [0xBB; 32],
            signature: vec![0xCC; usize::from(u16::MAX) + 1],
        };
        let err = token
            .try_encode()
            .expect_err("oversized direct signature should not encode");
        assert!(matches!(
            err,
            EncodeError::SignatureTooLong {
                max,
                actual
            } if max == usize::from(u16::MAX) && actual == usize::from(u16::MAX) + 1
        ));
        assert!(matches!(
            AdmissionToken::decode(&token.encode()),
            Err(DecodeError::Truncated { .. })
        ));
    }
    #[expect(
        clippy::duration_suboptimal_units,
        reason = "Unix timestamps stay in whole seconds"
    )]
    #[test]
    fn verify_accepts_valid_token() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let mut rng = StdRng::seed_from_u64(42);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint");
        let verifier = AdmissionTokenVerifier::try_new(
            MlDsaSuite::MlDsa44,
            keypair.public_key().to_vec(),
            Duration::from_mins(15),
            Duration::from_secs(5),
            replay_store(900),
        )
        .expect("generated verifier key must match ML-DSA-44");
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_100);
        verifier
            .verify(&token, &RELAY_ID, &TRANSCRIPT, now)
            .expect("verify");
    }
    #[test]
    fn admission_token_verifier_rejects_invalid_public_keys_at_construction() {
        let id = TOKEN_CASES[2].0;
        let err = AdmissionTokenVerifier::try_new(
            MlDsaSuite::MlDsa44,
            Vec::new(),
            Duration::from_mins(15),
            Duration::from_secs(5),
            replay_store(900),
        )
        .expect_err("invalid issuer public key must fail at verifier construction");
        match err {
            VerifierConfigError::PublicKey(MlDsaError::BadEncoding(err)) => {
                assert!(err.to_string().contains("public key"), "{id}");
            }
            other => panic!("{id}: expected ML-DSA public-key config error, got {other:?}"),
        }
        let id = TOKEN_CASES[11].0;
        let suite = MlDsaSuite::MlDsa44;
        let keypair = generate_mldsa_keypair(suite).expect("ML-DSA keypair generation");
        let mut bad_public_key = keypair.public_key().to_vec();
        bad_public_key.pop();
        let err = AdmissionTokenVerifier::try_new(
            suite,
            bad_public_key,
            Duration::from_mins(15),
            Duration::from_secs(5),
            replay_store(900),
        )
        .expect_err("bad verifier public key length must fail during construction");
        match err {
            VerifierConfigError::PublicKey(MlDsaError::BadEncoding(err)) => {
                assert!(err.to_string().contains("public key"), "{id}");
            }
            other => panic!("{id}: expected ML-DSA public-key config error, got {other:?}"),
        }
    }

    #[test]
    fn admission_token_verifier_rejects_malformed_signatures_before_replay() {
        let id = TOKEN_CASES[12].0;
        let mut fixture = minted_token_with_expectation(0x51A, 300, "ML-DSA keypair generation");
        fixture
            .token
            .signature
            .truncate(fixture.token.signature.len() - 1);
        let (verifier, store) = fixture.verifier_with_store(900, 900, 5);
        let now = fixture.issued + Duration::from_secs(5);
        let err = verifier
            .verify(&fixture.token, &RELAY_ID, &TRANSCRIPT, now)
            .expect_err("bad signature length must fail");
        assert_mldsa_bad_encoding(err, "signature", id);
        assert_eq!(
            store.lock().expect("store lock").len(now).expect("len"),
            0,
            "{id}"
        );
        let id = TOKEN_CASES[13].0;
        let mut fixture = minted_token_with_expectation(0x51A0, 300, "ML-DSA keypair generation");
        fixture.token.signature.fill(0);
        fixture
            .token
            .signature
            .truncate(fixture.token.signature.len() - 1);
        let (verifier, store) = fixture.verifier_with_store(900, 900, 5);
        let now = fixture.issued + Duration::from_secs(5);
        let err = verifier
            .verify(&fixture.token, &RELAY_ID, &TRANSCRIPT, now)
            .expect_err("short all-zero signature must remain a malformed signature");
        assert_mldsa_bad_encoding(err, "signature", id);
        assert_eq!(
            store.lock().expect("store lock").len(now).expect("len"),
            0,
            "{id}"
        );
    }

    #[test]
    fn admission_token_verifier_rejects_inert_signature_before_replay() {
        let id = TOKEN_CASES[14].0;
        let mut fixture = minted_token_with_expectation(0x5A, 300, "ML-DSA keypair generation");
        fixture.token.signature.fill(0);
        let (verifier, store) = fixture.verifier_with_store(900, 900, 5);
        let now = fixture.issued + Duration::from_secs(5);
        let err = verifier
            .verify(&fixture.token, &RELAY_ID, &TRANSCRIPT, now)
            .expect_err("all-zero signature must fail before backend verification");
        assert!(matches!(err, VerifyError::InertSignature), "{id}");
        assert_eq!(
            store.lock().expect("store lock").len(now).expect("len"),
            0,
            "{id}"
        );
    }
    #[test]
    fn required_replay_store_makes_admission_tokens_single_use() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let mut rng = StdRng::seed_from_u64(7);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint");
        let verifier = AdmissionTokenVerifier::try_new(
            MlDsaSuite::MlDsa44,
            keypair.public_key().to_vec(),
            Duration::from_mins(15),
            Duration::from_secs(1),
            replay_store(900),
        )
        .expect("generated verifier key must match ML-DSA-44");
        verifier
            .verify(
                &token,
                &RELAY_ID,
                &TRANSCRIPT,
                issued + Duration::from_secs(1),
            )
            .expect("first use");
        let replay = verifier
            .verify(
                &token,
                &RELAY_ID,
                &TRANSCRIPT,
                issued + Duration::from_secs(2),
            )
            .expect_err("second use must be rejected");
        assert!(matches!(replay, VerifyError::Replay(_)));
    }
    #[expect(
        clippy::duration_suboptimal_units,
        reason = "Unix timestamps stay in whole seconds"
    )]
    #[test]
    fn verify_rejects_relay_mismatch() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let mut rng = StdRng::seed_from_u64(7);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint");
        let verifier = AdmissionTokenVerifier::try_new(
            MlDsaSuite::MlDsa44,
            keypair.public_key().to_vec(),
            Duration::from_mins(15),
            Duration::from_secs(5),
            replay_store(900),
        )
        .expect("generated verifier key must match ML-DSA-44");
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_100);
        let result = verifier.verify(&token, &[0xEF; 32], &TRANSCRIPT, now);
        assert!(matches!(result, Err(VerifyError::RelayMismatch)));
    }
    #[test]
    fn verify_rejects_invalid_temporal_bounds_before_signature_preflight() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let mut rng = StdRng::seed_from_u64(0x0BAD_5EED);
        let mut token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint");
        token.expires_at = token.issued_at;
        token.signature.clear();
        let verifier = AdmissionTokenVerifier::try_new(
            MlDsaSuite::MlDsa44,
            keypair.public_key().to_vec(),
            Duration::from_mins(15),
            Duration::from_secs(5),
            replay_store(900),
        )
        .expect("generated verifier key must match ML-DSA-44");
        let err = verifier
            .verify(
                &token,
                &RELAY_ID,
                &TRANSCRIPT,
                issued + Duration::from_secs(1),
            )
            .expect_err("invalid temporal bounds must fail before signature checks");
        assert!(matches!(err, VerifyError::InvalidTemporalBounds));
    }
    #[test]
    fn frame_detection() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let mut rng = StdRng::seed_from_u64(99);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            UNIX_EPOCH + Duration::from_secs(1_700_000_600),
            0,
            &mut rng,
        )
        .expect("mint");
        let encoded = token.encode();
        assert!(frame_looks_like_token(&encoded));
    }
    #[test]
    fn mint_rejects_subsecond_timestamps_in_whole_second_wire_format() {
        let whole = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        // SystemTime uses 100 ns ticks on Windows. A smaller offset would be
        // lost before mint sees the timestamp and would test a whole second.
        let tick = Duration::from_nanos(if cfg!(windows) { 100 } else { 1 });
        let subsecond = whole + tick;
        assert_eq!(subsecond.duration_since(whole).unwrap(), tick);
        let mut rng = StdRng::seed_from_u64(0x51EC);
        let issued_error = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            &[],
            [0; 32],
            RELAY_ID,
            TRANSCRIPT,
            subsecond,
            whole + Duration::from_secs(60),
            0,
            &mut rng,
        )
        .expect_err("subsecond issued_at must not be truncated");
        assert!(matches!(
            issued_error,
            MintError::NonCanonicalTimestamp { field: "issued_at" }
        ));
        let expires_error = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            &[],
            [0; 32],
            RELAY_ID,
            TRANSCRIPT,
            whole,
            subsecond + Duration::from_secs(60),
            0,
            &mut rng,
        )
        .expect_err("subsecond expires_at must not be truncated");
        assert!(matches!(
            expires_error,
            MintError::NonCanonicalTimestamp {
                field: "expires_at"
            }
        ));
    }
    #[test]
    fn admission_token_mint_matrix() {
        let id = TOKEN_CASES[4].0;
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let mut rng = StdRng::seed_from_u64(321);
        let err = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            UNIX_EPOCH + Duration::from_secs(1_700_000_600),
            0x01,
            &mut rng,
        )
        .expect_err("mint should reject non-zero flags");
        assert!(matches!(err, MintError::InvalidFlags(0x01)), "{id}");
        let id = TOKEN_CASES[5].0;
        let suite = MlDsaSuite::MlDsa44;
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let mut rng = StdRng::seed_from_u64(0x5EC);
        let err = AdmissionToken::mint(
            suite,
            &[],
            [0xEF; 32],
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect_err("invalid secret key length must fail before signing");
        assert_mint_mldsa_bad_encoding(err, "secret key", id);
        let id = TOKEN_CASES[6].0;
        let suite = MlDsaSuite::MlDsa44;
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let secret_key = vec![0u8; suite.secret_key_len()];
        let mut rng = StdRng::seed_from_u64(0x5EED);
        let err = AdmissionToken::mint(
            suite,
            &secret_key,
            [0xEF; 32],
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect_err("all-zero secret key material must fail before signing");
        match err {
            MintError::Signature(err) => {
                let message = err.to_string();
                assert!(
                    message.contains("all zero"),
                    "{id}: unexpected error: {message}"
                );
            }
            other => panic!("{id}: expected all-zero secret key error, got {other:?}"),
        }
        let id = TOKEN_CASES[7].0;
        let suite = MlDsaSuite::MlDsa44;
        let keypair = generate_mldsa_keypair(suite).expect("ML-DSA keypair generation");
        let expected = compute_issuer_fingerprint(keypair.public_key());
        let mut actual = expected;
        actual[0] ^= 0xFF;
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let mut rng = FailingTryRng;
        let err = AdmissionToken::mint(
            suite,
            keypair.secret_key(),
            actual,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect_err("fingerprint mismatch must fail before RNG or signing");
        assert!(
            matches!(
                err,
                MintError::IssuerFingerprintMismatch {
                    expected: found_expected,
                    actual: found_actual,
                } if found_expected == expected && found_actual == actual
            ),
            "{id}"
        );
    }
    #[test]
    fn mint_reports_rng_failure() {
        let suite = MlDsaSuite::MlDsa44;
        let keypair = generate_mldsa_keypair(suite).expect("ML-DSA keypair generation");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_600);
        let mut rng = FailingTryRng;
        let err = AdmissionToken::mint(
            suite,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect_err("mint should surface RNG failure");
        match err {
            MintError::RandomBytes { operation, message } => {
                assert_eq!(operation, "minting admission token nonce");
                assert!(message.contains("failing admission token RNG"));
            }
            other => panic!("expected RNG failure, got {other:?}"),
        }
    }
    #[test]
    fn fill_random_rejects_all_zero_nonce_material() {
        let mut rng = FixedTryRng { byte: 0 };
        let mut nonce = [0u8; 16];
        let err = fill_random(&mut rng, "minting admission token nonce", &mut nonce)
            .expect_err("all-zero token nonce material must fail");
        match err {
            MintError::RandomBytes { operation, message } => {
                assert_eq!(operation, "minting admission token nonce");
                assert!(message.contains("all-zero material"));
            }
            other => panic!("expected all-zero nonce RandomBytes error, got {other:?}"),
        }

        let mut rng = FixedTryRng { byte: 0xA5 };
        let error = fill_random(&mut rng, "minting admission token nonce", &mut nonce)
            .expect_err("stuck nonzero token RNG material must fail");
        assert!(matches!(
            error,
            MintError::RandomBytes { operation, message }
                if operation == "minting admission token nonce"
                    && message.contains("all-identical-byte material")
        ));
    }
    #[test]
    fn admission_token_temporal_matrix() {
        let id = TOKEN_CASES[9].0;
        let limits = TokenStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let mut store = InMemoryTokenStore::new(limits).expect("store");
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let expired = now - Duration::from_secs(1);
        let too_far = now + Duration::from_secs(301);
        let expired_outcome = store
            .insert([0xAA; 32], expired, now)
            .expect("expired insert");
        assert_eq!(expired_outcome.status, TokenInsertStatus::Expired, "{id}");
        let ttl_outcome = store.insert([0xBB; 32], too_far, now).expect("ttl insert");
        assert_eq!(ttl_outcome.status, TokenInsertStatus::TtlExceeded, "{id}");
        assert_eq!(store.len(now).expect("len"), 0, "{id}");
    }
    #[test]
    fn token_store_limits_enforce_first_release_ceiling() {
        let ttl = Duration::from_secs(1);
        assert!(TokenStoreLimits::new(TOKEN_STORE_MAX_ENTRIES_V1, ttl).is_ok());
        assert_eq!(
            TokenStoreLimits::new(TOKEN_STORE_MAX_ENTRIES_V1 + 1, ttl)
                .expect_err("capacity above the first-release ceiling"),
            TokenStoreError::CapacityTooLarge {
                requested: TOKEN_STORE_MAX_ENTRIES_V1 + 1,
                limit: TOKEN_STORE_MAX_ENTRIES_V1,
            }
        );
        assert!(matches!(
            InMemoryTokenStore::new(TokenStoreLimits {
                max_entries: TOKEN_STORE_MAX_ENTRIES_V1 + 1,
                max_ttl: ttl,
            }),
            Err(TokenStoreError::CapacityTooLarge { .. })
        ));
        assert_eq!(
            PersistentTokenStore::load(
                PathBuf::new(),
                TokenStoreLimits::new(1, ttl).expect("limits"),
                UNIX_EPOCH,
            )
            .expect_err("empty persistent path"),
            TokenStoreError::PathEmpty
        );
    }
    #[test]
    fn token_store_fails_closed_without_evicting_active_records() {
        let limits = TokenStoreLimits::new(2, Duration::from_secs(120)).expect("limits");
        let mut store = InMemoryTokenStore::new(limits).expect("store");
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let a_exp = now + Duration::from_secs(60);
        let b_exp = now + Duration::from_secs(90);
        let c_exp = now + Duration::from_secs(30);
        let insert_a = store.insert([0x01; 32], a_exp, now).expect("insert a");
        assert_eq!(insert_a.status, TokenInsertStatus::Accepted);
        let insert_b = store.insert([0x02; 32], b_exp, now).expect("insert b");
        assert_eq!(insert_b.status, TokenInsertStatus::Accepted);
        let insert_c = store.insert([0x03; 32], c_exp, now).expect("insert c");
        assert_eq!(insert_c.status, TokenInsertStatus::Capacity);
        assert!(store.contains(&[0x01; 32], now).expect("contains a"));
        assert!(store.contains(&[0x02; 32], now).expect("contains b"));
        assert!(!store.contains(&[0x03; 32], now).expect("contains c"));
        assert_eq!(store.len(now).expect("len"), 2);
    }
    #[test]
    fn in_memory_store_never_regresses_observed_time() {
        let limits = TokenStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let mut store = InMemoryTokenStore::new(limits).expect("store");
        let initial = UNIX_EPOCH + Duration::from_secs(1_000);
        let expiry = UNIX_EPOCH + Duration::from_secs(1_100);
        let rollback = UNIX_EPOCH + Duration::from_secs(1_050);
        store
            .insert([0xA5; 32], expiry, initial)
            .expect("insert marker");
        assert!(
            !store
                .contains(&[0xA5; 32], expiry)
                .expect("contains at expiry")
        );
        assert!(
            !store
                .contains(&[0xA5; 32], rollback)
                .expect("contains after rollback")
        );
        assert_eq!(store.len(rollback).expect("len after rollback"), 0);
        assert_eq!(
            store
                .insert([0x5A; 32], expiry, rollback)
                .expect("insert after rollback")
                .status,
            TokenInsertStatus::Expired
        );
    }
    #[test]
    fn admission_token_replay_store_matrix() {
        let id = TOKEN_CASES[10].0;
        let fixture =
            minted_token_with_expectation(13, 300, "ML-DSA keypair generation should succeed");
        let (verifier, store) = fixture.verifier_with_store(900, 900, 5);
        let now = fixture.issued + Duration::from_secs(5);
        verifier
            .verify(&fixture.token, &RELAY_ID, &TRANSCRIPT, now)
            .expect("first use");
        let err = verifier
            .verify(&fixture.token, &RELAY_ID, &TRANSCRIPT, now)
            .expect_err("replay must be blocked");
        assert_eq!(format!("{err:#?}"), "token replay detected");
        assert_eq!(
            format!("{verifier:?}"),
            "AdmissionTokenVerifier { max_ttl: 900s, clock_skew: 5s, .. }"
        );
        assert_eq!(
            format!("{:?}", &*store.lock().expect("store lock")),
            "InMemoryTokenStore { capacity: 4, records: 1, .. }"
        );
        assert!(matches!(err, VerifyError::Replay(_)), "{id}");
    }
    #[test]
    fn known_replay_is_rejected_before_signature_verification() {
        let fixture =
            minted_token_with_expectation(0xA11CE, 300, "ML-DSA keypair generation should succeed");
        let (mut verifier, _store) = fixture.verifier_with_store(900, 900, 5);
        let now = fixture.issued + Duration::from_secs(5);
        verifier
            .verify(&fixture.token, &RELAY_ID, &TRANSCRIPT, now)
            .expect("first use");
        // A different parameter set would reject the signature's length if
        // verification ran. A known replay must be rejected from durable state first.
        verifier.issuer_key = Arc::new(
            MlDsaPreparedVerifyingKey::new(
                MlDsaSuite::MlDsa65,
                &[1; crate::ML_DSA_65_PUBLIC_KEY_BYTES],
            )
            .unwrap(),
        );
        let err = verifier
            .verify(&fixture.token, &RELAY_ID, &TRANSCRIPT, now)
            .expect_err("persisted replay must short-circuit ML-DSA preflight");
        assert!(matches!(err, VerifyError::Replay(_)));
    }
    #[test]
    fn pending_replay_reservation_rejects_concurrent_duplicate() {
        let fixture = minted_token_with_expectation(
            0x00C0_FFEE,
            300,
            "ML-DSA keypair generation should succeed",
        );
        let (verifier, _store) = fixture.verifier_with_store(900, 900, 5);
        let now = fixture.issued + Duration::from_secs(5);
        let reservation = verifier
            .reserve_replay(&fixture.token, now)
            .expect("first in-process reservation");
        let err = verifier
            .reserve_replay(&fixture.token, now)
            .expect_err("concurrent copy must be rejected before ML-DSA verification");
        assert!(matches!(err, VerifyError::Replay(_)));
        verifier.release_replay(reservation);
        verifier
            .reserve_replay(&fixture.token, now)
            .expect("failed verification releases the reservation");
    }
    #[test]
    fn verifier_retains_replay_marker_through_clock_skew_window() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = issued + Duration::from_secs(60);
        let clock_skew = Duration::from_secs(5);
        let mut rng = StdRng::seed_from_u64(0x5A17);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint");
        let limits =
            TokenStoreLimits::new(4, Duration::from_secs(70)).expect("replay store limits");
        let store = Arc::new(Mutex::new(InMemoryTokenStore::new(limits).expect("store")));
        let verifier = AdmissionTokenVerifier::try_new(
            MlDsaSuite::MlDsa44,
            keypair.public_key().to_vec(),
            Duration::from_secs(60),
            clock_skew,
            store,
        )
        .expect("generated verifier key must match ML-DSA-44");
        verifier
            .verify(
                &token,
                &RELAY_ID,
                &TRANSCRIPT,
                issued - Duration::from_secs(4),
            )
            .expect("first use inside the early clock-skew allowance");
        let replay = verifier
            .verify(
                &token,
                &RELAY_ID,
                &TRANSCRIPT,
                expires + Duration::from_secs(4),
            )
            .expect_err("replay inside the accepted skew window must remain blocked");
        assert!(matches!(replay, VerifyError::Replay(_)));
    }
    #[test]
    fn invalid_signatures_do_not_poison_replay_store() {
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let fingerprint = compute_issuer_fingerprint(keypair.public_key());
        let issued = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expires = issued + Duration::from_secs(300);
        let mut rng = StdRng::seed_from_u64(77);
        let mut token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            fingerprint,
            RELAY_ID,
            TRANSCRIPT,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint");
        token.signature[0] ^= 0xFF;
        let limits = TokenStoreLimits::new(4, Duration::from_mins(15)).expect("limits");
        let store: Arc<Mutex<dyn TokenStore + Send>> =
            Arc::new(Mutex::new(InMemoryTokenStore::new(limits).expect("store")));
        let verifier = AdmissionTokenVerifier::try_new(
            MlDsaSuite::MlDsa44,
            keypair.public_key().to_vec(),
            Duration::from_mins(15),
            Duration::from_secs(5),
            store.clone(),
        )
        .expect("generated verifier key must match ML-DSA-44");
        let now = issued + Duration::from_secs(5);
        let err = verifier
            .verify(&token, &RELAY_ID, &TRANSCRIPT, now)
            .expect_err("invalid signature should be rejected");
        assert!(matches!(err, VerifyError::Signature(_)));
        assert_eq!(store.lock().expect("store lock").len(now).expect("len"), 0);
    }
    #[test]
    fn persistent_store_materializes_empty_ledger_on_load() {
        let limits = TokenStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("nested/replay_store.norito");
        let mut store = PersistentTokenStore::load(&path, limits, now).expect("create ledger");
        assert_eq!(store.len(now).expect("len"), 0);
        assert!(
            std::fs::metadata(&path).expect("ledger metadata").len() > 0,
            "startup must materialize a parseable durable snapshot"
        );
        let bytes = std::fs::read(&path).expect("read canonical snapshot");
        let snapshot: TokenStoreSnapshot =
            decode_canonical_with_limits(&bytes, limits.decode_limits())
                .expect("materialized snapshot must be canonical");
        assert_eq!(snapshot.version, TOKEN_STORE_SNAPSHOT_VERSION_V1);
        assert!(snapshot.entries.is_empty());
        drop(store);
        let mut reloaded = PersistentTokenStore::load(&path, limits, now).expect("reload ledger");
        assert_eq!(reloaded.len(now).expect("len"), 0);
    }
    #[test]
    fn persistent_store_rejects_bare_legacy_snapshot() {
        let limits = TokenStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("bare-replay-store.norito");
        let snapshot = TokenStoreSnapshot {
            version: TOKEN_STORE_SNAPSHOT_VERSION_V1,
            high_watermark_secs: 10_000,
            high_watermark_nanos: 0,
            entries: Vec::new(),
        };
        let bare = norito::codec::encode_adaptive(&snapshot);
        write_private_test_file(&path, &bare);
        let error = PersistentTokenStore::load(&path, limits, now)
            .expect_err("a snapshot without a canonical Norito header must fail closed");
        assert!(matches!(error, TokenStoreError::Parse(_)));
    }
    #[test]
    fn persistent_store_blocks_replay_after_restart() {
        let limits = TokenStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("replay_store.txt");
        {
            let mut store = PersistentTokenStore::load(&path, limits, now).expect("load");
            let expires = now + Duration::from_secs(60);
            let outcome = store.insert([0xAA; 32], expires, now).expect("insert");
            assert_eq!(outcome.status, TokenInsertStatus::Accepted);
            assert!(store.contains(&[0xAA; 32], now).expect("contains"));
        }
        let mut store = PersistentTokenStore::load(&path, limits, now).expect("reload");
        assert!(store.contains(&[0xAA; 32], now).expect("contains"));
        let duplicate = store
            .insert([0xAA; 32], now + Duration::from_secs(30), now)
            .expect("duplicate insert");
        assert_eq!(duplicate.status, TokenInsertStatus::Duplicate);
    }
    #[test]
    fn persistent_store_queries_do_not_write_and_rollback_fails_closed() {
        let limits = TokenStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let initial = UNIX_EPOCH + Duration::from_secs(1_000);
        let expiry = UNIX_EPOCH + Duration::from_secs(1_100);
        let rollback = UNIX_EPOCH + Duration::from_secs(1_050);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("query-clock-high-water.norito");
        {
            let mut store = PersistentTokenStore::load(&path, limits, initial).expect("load");
            store
                .insert([0xA5; 32], expiry, initial)
                .expect("insert marker");
            let snapshot_before_query = std::fs::read(&path).expect("read snapshot before query");
            assert!(!store.contains(&[0xA5; 32], expiry).expect("expiry query"));
            assert_eq!(store.len(expiry).expect("active length at expiry"), 0);
            assert_eq!(
                std::fs::read(&path).expect("read snapshot after query"),
                snapshot_before_query,
                "read-only queries must not force an atomic snapshot rewrite"
            );
        }
        let mut reloaded =
            PersistentTokenStore::load(&path, limits, rollback).expect("rollback reload");
        assert!(
            reloaded
                .contains(&[0xA5; 32], rollback)
                .expect("rollback query"),
            "the retained replay record must become active again after rollback"
        );
        assert_eq!(
            reloaded
                .insert([0xA5; 32], expiry, rollback)
                .expect("rollback insert")
                .status,
            TokenInsertStatus::Duplicate
        );
    }
    #[test]
    fn persistent_store_durably_observes_rejected_insert_time() {
        let limits = TokenStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let initial = UNIX_EPOCH + Duration::from_secs(1_000);
        let observed = UNIX_EPOCH + Duration::from_mins(20);
        let rollback = UNIX_EPOCH + Duration::from_secs(1_050);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("rejected-clock-high-water.norito");
        {
            let mut store = PersistentTokenStore::load(&path, limits, initial).expect("load");
            assert_eq!(
                store
                    .insert([0xA5; 32], observed, observed)
                    .expect("expired insert")
                    .status,
                TokenInsertStatus::Expired
            );
        }
        let mut reloaded =
            PersistentTokenStore::load(&path, limits, rollback).expect("rollback reload");
        assert_eq!(
            reloaded
                .insert([0x5A; 32], observed, rollback)
                .expect("rollback insert")
                .status,
            TokenInsertStatus::Expired
        );
    }
    #[test]
    fn persistent_store_retries_dirty_snapshot_after_failed_write() {
        let limits = TokenStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let expiry = now + Duration::from_secs(120);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("dirty-retry.norito");
        let mut store = PersistentTokenStore::load(&path, limits, now).expect("load");
        let blocker = std::fs::File::open(&path).expect("open original snapshot");
        blocker.try_lock().expect("block publication before rename");
        let error = store
            .insert([0xA5; 32], expiry, now)
            .expect_err("the first snapshot write must fail");
        assert!(matches!(error, TokenStoreError::Io(_)));
        drop(blocker);

        assert!(
            store
                .contains(&[0xA5; 32], now)
                .expect("a later query must retry the dirty snapshot")
        );
        drop(store);

        let mut reloaded = PersistentTokenStore::load(&path, limits, now).expect("reload");
        assert!(
            reloaded
                .contains(&[0xA5; 32], now)
                .expect("failed-write insertion must survive restart after retry")
        );
    }
    #[test]
    fn persistent_store_preserves_subsecond_expiry_and_high_watermark() {
        let limits = TokenStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let initial = UNIX_EPOCH + Duration::new(1_000, 100_000_000);
        let expiry = UNIX_EPOCH + Duration::new(1_100, 500_000_000);
        let before_expiry = UNIX_EPOCH + Duration::new(1_100, 250_000_000);
        let dir = tempdir().expect("tempdir");
        let expiry_path = dir.path().join("subsecond-expiry.norito");
        {
            let mut store =
                PersistentTokenStore::load(&expiry_path, limits, initial).expect("load");
            assert_eq!(
                store
                    .insert([0xA5; 32], expiry, initial)
                    .expect("insert marker")
                    .status,
                TokenInsertStatus::Accepted
            );
        }
        let mut reloaded = PersistentTokenStore::load(&expiry_path, limits, before_expiry)
            .expect("reload before subsecond expiry");
        assert!(
            reloaded
                .contains(&[0xA5; 32], before_expiry)
                .expect("marker remains active")
        );
        assert_eq!(
            reloaded
                .insert([0xA5; 32], expiry, before_expiry)
                .expect("duplicate marker")
                .status,
            TokenInsertStatus::Duplicate
        );
        drop(reloaded);

        let high_water_path = dir.path().join("subsecond-high-water.norito");
        let observed = UNIX_EPOCH + Duration::new(1_200, 500_000_000);
        let rollback = UNIX_EPOCH + Duration::new(1_200, 250_000_000);
        let rollback_expiry = UNIX_EPOCH + Duration::new(1_200, 400_000_000);
        {
            let mut store =
                PersistentTokenStore::load(&high_water_path, limits, initial).expect("load");
            assert_eq!(
                store
                    .insert([0x5A; 32], observed, observed)
                    .expect("expired observation")
                    .status,
                TokenInsertStatus::Expired
            );
        }
        let mut reloaded = PersistentTokenStore::load(&high_water_path, limits, rollback)
            .expect("reload after subsecond rollback");
        assert_eq!(
            reloaded
                .insert([0x3C; 32], rollback_expiry, rollback)
                .expect("rollback insert")
                .status,
            TokenInsertStatus::Expired
        );
    }
    #[test]
    fn persistent_store_capacity_preserves_active_records_across_restart() {
        let limits = TokenStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(50_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("persist_store.txt");
        let mut store = PersistentTokenStore::load(&path, limits, now).expect("load");
        let _ = store
            .insert([0x01; 32], now + Duration::from_secs(10), now)
            .expect("insert a");
        let _ = store
            .insert([0x02; 32], now + Duration::from_secs(20), now)
            .expect("insert b");
        let rejected = store
            .insert([0x03; 32], now + Duration::from_secs(30), now)
            .expect("insert c");
        assert_eq!(rejected.status, TokenInsertStatus::Capacity);
        drop(store);
        let mut store = PersistentTokenStore::load(&path, limits, now).expect("reload");
        assert!(store.contains(&[0x01; 32], now).expect("contains a"));
        assert!(store.contains(&[0x02; 32], now).expect("contains b"));
        assert!(!store.contains(&[0x03; 32], now).expect("contains c"));
        assert_eq!(store.len(now).expect("len"), 2);
    }
    #[test]
    fn persistent_store_prunes_expired_on_load() {
        let limits = TokenStoreLimits::new(2, Duration::from_secs(120)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("prune_store.txt");
        let expired_secs = (now - Duration::from_secs(10))
            .duration_since(UNIX_EPOCH)
            .expect("expired >= epoch")
            .as_secs();
        let valid_secs = (now + Duration::from_secs(10))
            .duration_since(UNIX_EPOCH)
            .expect("valid >= epoch")
            .as_secs();
        write_token_store_snapshot(
            &path,
            vec![
                TokenStoreEntry {
                    id: [0xAA; 32],
                    expires_at_secs: expired_secs,
                    expires_at_nanos: 0,
                },
                TokenStoreEntry {
                    id: [0xBB; 32],
                    expires_at_secs: valid_secs,
                    expires_at_nanos: 0,
                },
            ],
        );
        let mut store = PersistentTokenStore::load(&path, limits, now).expect("load");
        assert!(!store.contains(&[0xAA; 32], now).expect("contains expired"));
        assert!(store.contains(&[0xBB; 32], now).expect("contains active"));
        assert_eq!(store.len(now).expect("len"), 1);
    }
    #[test]
    fn persistent_store_rejects_noncanonical_snapshot_nanoseconds() {
        let limits = TokenStoreLimits::new(2, Duration::from_secs(120)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("noncanonical-nanoseconds.norito");
        let snapshot = TokenStoreSnapshot {
            version: TOKEN_STORE_SNAPSHOT_VERSION_V1,
            high_watermark_secs: 10_000,
            high_watermark_nanos: 1_000_000_000,
            entries: Vec::new(),
        };
        write_private_test_file(
            &path,
            &encode_canonical(&snapshot).expect("encode canonical timestamp fixture"),
        );
        let error = PersistentTokenStore::load(&path, limits, now)
            .expect_err("noncanonical nanoseconds must fail closed");
        assert!(
            matches!(error, TokenStoreError::Parse(message) if message.contains("noncanonical nanoseconds"))
        );
    }
    #[test]
    fn admission_token_persistence_matrix() {
        let id = TOKEN_CASES[15].0;
        let fixture = PersistentStoreFixture::new(4, 120, 10_000, "duplicate_store.txt");
        fixture.write(vec![
            TokenStoreEntry {
                id: [0xAA; 32],
                expires_at_secs: 10_030,
                expires_at_nanos: 0,
            },
            TokenStoreEntry {
                id: [0xAA; 32],
                expires_at_secs: 10_060,
                expires_at_nanos: 0,
            },
        ]);
        let err = fixture.load().expect_err("duplicate id should fail");
        let message = store_parse_message(err, id);
        assert!(
            message.contains("duplicate"),
            "{id}: unexpected error: {message}"
        );
        assert!(
            message.contains("token id"),
            "{id}: unexpected error: {message}"
        );
        let id = TOKEN_CASES[16].0;
        let fixture = PersistentStoreFixture::new(4, 120, 10_000, "over_ttl_store.txt");
        fixture.write(vec![TokenStoreEntry {
            id: [0xAC; 32],
            expires_at_secs: 10_121,
            expires_at_nanos: 0,
        }]);
        let err = fixture.load().expect_err("over-TTL entry should fail");
        assert!(store_parse_message(err, id).contains("max_ttl"), "{id}");
        let id = TOKEN_CASES[17].0;
        let fixture = PersistentStoreFixture::new(1, 120, 10_000, "over_capacity_store.txt");
        fixture.write(vec![
            TokenStoreEntry {
                id: [0xAD; 32],
                expires_at_secs: 10_030,
                expires_at_nanos: 0,
            },
            TokenStoreEntry {
                id: [0xAE; 32],
                expires_at_secs: 10_060,
                expires_at_nanos: 0,
            },
        ]);
        let err = fixture
            .load()
            .expect_err("over-capacity snapshot should fail");
        assert!(store_parse_message(err, id).contains("capacity"), "{id}");
        let id = TOKEN_CASES[18].0;
        let fixture = PersistentStoreFixture::new(2, 120, 10_000, "empty_store.txt");
        write_private_test_file(&fixture.path, b"");
        let err = fixture.load().expect_err("empty snapshot should fail");
        assert!(store_parse_message(err, id).contains("empty"), "{id}");
        let id = TOKEN_CASES[19].0;
        let fixture = PersistentStoreFixture::new(4, 120, 10_000, "overflow_store.txt");
        fixture.write(vec![TokenStoreEntry {
            id: [0xBB; 32],
            expires_at_secs: u64::MAX,
            expires_at_nanos: 0,
        }]);
        let err = fixture.load().expect_err("overflow should fail");
        let message = store_parse_message(err, id);
        assert!(
            message.contains("expiry"),
            "{id}: unexpected error: {message}"
        );
        assert!(
            message.contains("overflows"),
            "{id}: unexpected error: {message}"
        );
        let id = TOKEN_CASES[20].0;
        let fixture = PersistentStoreFixture::new(2, 120, 10_000, "invalid_store.txt");
        write_private_test_file(&fixture.path, b"not norito");
        let err = fixture.load().expect_err("invalid snapshot should fail");
        assert!(matches!(err, TokenStoreError::Parse(_)), "{id}");
        let id = TOKEN_CASES[21].0;
        let fixture = PersistentStoreFixture::new(2, 120, 10_000, "single_owner.norito");
        let owner = fixture.load().expect("first owner");
        let error = fixture
            .load()
            .expect_err("a second ledger owner must fail closed");
        assert!(
            matches!(&error, TokenStoreError::Io(message) if message.contains("exclusive replay-ledger lock")),
            "{id}: unexpected concurrent-owner error: {error:?}"
        );
        drop(owner);
        fixture.load().expect("lock released with owner");
        #[cfg(unix)]
        assert_replaced_lock_invalidates_owner(&fixture);
    }
    // typed-matrix-residual:end token-runners

    #[cfg(unix)]
    fn assert_replaced_lock_invalidates_owner(fixture: &PersistentStoreFixture) {
        let sidecar = fixture.path.with_extension("norito.lock");
        let saved = fixture.path.with_file_name("saved.lock");
        let now = fixture.now;
        let expiry = now + Duration::from_secs(60);
        let id = [0xAB; 32];
        let mut stale = fixture.load().unwrap();
        std::fs::rename(&sidecar, &saved).unwrap();
        let mut current = fixture.load().unwrap();
        assert_eq!(
            current.insert(id, expiry, now).unwrap().status,
            TokenInsertStatus::Accepted
        );
        assert_eq!(
            format!("{current:?}"),
            "PersistentTokenStore { capacity: 2, records: 1, .. }"
        );
        let committed = std::fs::read(&fixture.path).unwrap();
        assert!(matches!(
            stale.contains(&id, now),
            Err(TokenStoreError::Io(_))
        ));
        drop(current);
        std::fs::rename(saved, sidecar).unwrap();
        assert!(stale.len(now).is_err());
        assert!(stale.purge_expired(now).is_err());
        assert!(stale.insert(id, expiry, now).is_err());
        assert!(stale.records.is_empty());
        assert_eq!(std::fs::read(&fixture.path).unwrap(), committed);
        drop(stale);
        assert!(fixture.load().unwrap().contains(&id, now).unwrap());
    }
}

#[cfg(test)]
mod captured_schema_tests;
