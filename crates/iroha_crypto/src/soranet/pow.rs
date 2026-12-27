//! `PoW` ticket helpers for the `SoraNet` admission protocol.
//!
//! Persistent ticket-consumption snapshots are hard-bounded, decoded under
//! explicit Norito limits, and loaded only from stable direct regular files.
use super::{
    replay_lock::ExclusiveLedgerLock,
    snapshot_file::{
        BoundedWriter, create_temporary_direct_regular_file, read_optional_bounded_regular_file,
    },
};
use blake3::Hasher;
#[cfg(test)]
use norito::to_bytes;
use norito::{
    DecodeLimits,
    codec::{decode_exact_from_slice_with_limits, encode_adaptive},
    decode_canonical_with_limits,
    derive::{NoritoDeserialize, NoritoSerialize},
};
use soranet_pq::{MlDsaError, MlDsaSuite, sign_mldsa_from_os, verify_mldsa};
use std::{
    collections::HashMap,
    fmt,
    ops::Deref,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use zeroize::{Zeroize as _, Zeroizing};
/// Domain separator used when deriving Argon2 admission challenges.
pub(super) const CHALLENGE_DOMAIN: &[u8] = b"soranet.pow.challenge.v1";
/// Domain separator used when hashing Argon2 admission solutions.
pub(super) const SOLUTION_DOMAIN: &[u8] = b"soranet.pow.solution.v1";
/// Domain separator used when signing `SignedTicket` payloads.
pub const SIGNING_DOMAIN: &[u8; 28] = b"soranet.pow.signed_ticket.v1";
/// Domain separator used when hashing revocation fingerprints.
pub const REVOCATION_DOMAIN: &[u8] = b"soranet.pow.revocation.v1";
/// Domain separator used to bind admission credentials to an exact client hello.
pub const ADMISSION_TRANSCRIPT_DOMAIN: &[u8] = b"soranet.pow.admission_transcript.v1";
/// Domain separator for the exact relay/transcript commitment carried by a ticket.
pub const TICKET_BINDING_DOMAIN: &[u8] = b"soranet.pow.ticket_binding.v1";
/// Length of the serialized `PoW` ticket payload.
pub const TICKET_LEN: usize = 74;

fn clear_sensitive_vec(value: &mut Vec<u8>) {
    value.resize(value.capacity(), 0);
    value.as_mut_slice().zeroize();
    value.clear();
}

/// Fixed-width ticket serialization whose bearer bytes are redacted and
/// scrubbed on drop.
pub struct TicketBytes([u8; TICKET_LEN]);
impl TicketBytes {
    fn clear(&mut self) {
        self.0.zeroize();
    }
}
impl AsRef<[u8]> for TicketBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl Deref for TicketBytes {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl fmt::Debug for TicketBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TicketBytes(<redacted>)")
    }
}
impl Drop for TicketBytes {
    fn drop(&mut self) {
        self.clear();
    }
}
const SIGNED_TICKET_PAYLOAD_LEN: usize = SIGNING_DOMAIN.len() + TICKET_LEN + 32 + 32;
/// Maximum accepted bare Norito encoding for one signed ticket.
pub const SIGNED_TICKET_MAX_ENCODED_BYTES_V1: usize = 8 * 1024;
const SIGNED_TICKET_DECODE_MAX_NESTING_DEPTH_V1: usize = 8;
const REVOCATION_SNAPSHOT_BASE_LIMIT_BYTES: usize = 4 * 1024;
const REVOCATION_SNAPSHOT_ENTRY_LIMIT_BYTES: usize = 128;
const REVOCATION_SNAPSHOT_DECODE_MAX_NESTING_DEPTH_V1: usize = 8;
const REVOCATION_SNAPSHOT_VERSION_V1: u8 = 1;
/// First-release hard ceiling for persistent ticket-revocation entries.
pub const TICKET_REVOCATION_STORE_MAX_ENTRIES_V1: usize = 65_536;
/// Derive the mandatory admission transcript commitment for a serialized client hello.
///
/// The exact length and bytes are committed so an admission credential cannot
/// be moved to a different handshake, even when optional hello fields differ.
#[must_use]
pub fn derive_admission_transcript(client_hello: &[u8]) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(ADMISSION_TRANSCRIPT_DOMAIN);
    let length = u64::try_from(client_hello.len()).unwrap_or(u64::MAX);
    hasher.update(&length.to_be_bytes());
    hasher.update(client_hello);
    *hasher.finalize().as_bytes()
}
pub(super) fn ticket_binding_commitment(
    descriptor_commit: &[u8],
    relay_id: &[u8],
    transcript_hash: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(TICKET_BINDING_DOMAIN);
    for field in [descriptor_commit, relay_id, transcript_hash.as_slice()] {
        let length = u64::try_from(field.len()).unwrap_or(u64::MAX);
        hasher.update(&length.to_be_bytes());
        hasher.update(field);
    }
    *hasher.finalize().as_bytes()
}
/// Fixed-width Argon2 admission ticket attached to `SoraNet` circuit establishment.
#[derive(PartialEq, Eq, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::soranet::pow::Ticket")]
pub struct Ticket {
    /// Ticket format version (currently `1`).
    pub version: u8,
    /// Number of leading zero bits required in the solution.
    pub difficulty: u8,
    /// UNIX timestamp (seconds) when the ticket expires.
    pub expires_at: u64,
    /// Domain-separated commitment to the descriptor, relay, and admission transcript.
    ///
    /// Verifiers compare this field before performing proof work so a ticket
    /// cannot be moved to another admission attempt by chance.
    pub client_nonce: [u8; 32],
    /// Solution nonce satisfying the difficulty predicate.
    pub solution: [u8; 32],
}
impl fmt::Debug for Ticket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Ticket")
            .field("version", &self.version)
            .field("difficulty", &self.difficulty)
            .field("expires_at", &self.expires_at)
            .field("client_nonce", &"[REDACTED]")
            .field("solution", &"[REDACTED]")
            .finish()
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        self.zeroize_sensitive_fields();
    }
}
impl Ticket {
    /// Current ticket format version.
    pub const VERSION: u8 = 1;
    /// Serialize the ticket to a fixed-length zeroizing owner.
    #[must_use]
    pub fn to_bytes(&self) -> TicketBytes {
        let mut out = TicketBytes([0u8; TICKET_LEN]);
        out.0[0] = self.version;
        out.0[1] = self.difficulty;
        out.0[2..10].copy_from_slice(&self.expires_at.to_be_bytes());
        out.0[10..42].copy_from_slice(&self.client_nonce);
        out.0[42..74].copy_from_slice(&self.solution);
        out
    }
    /// Serialize the ticket to a `Vec<u8>`.
    #[must_use]
    pub fn to_vec(&self) -> Vec<u8> {
        self.to_bytes().as_ref().to_vec()
    }
    /// Parse a ticket from raw bytes.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Malformed`] if the payload length is not `TICKET_LEN`.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != TICKET_LEN {
            return Err(Error::Malformed(format!(
                "expected {TICKET_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        let mut cursor = 0usize;
        let version = read_ticket_byte(bytes, &mut cursor)?;
        if version != Self::VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let difficulty = read_ticket_byte(bytes, &mut cursor)?;
        let expires_at_bytes = read_ticket_field::<8>(bytes, &mut cursor)?;
        let expires_at = u64::from_be_bytes(expires_at_bytes);
        unix_time_from_secs(expires_at).ok_or(Error::ExpiryTimestampOverflow(expires_at))?;
        let client_nonce = Zeroizing::new(read_ticket_field::<32>(bytes, &mut cursor)?);
        let solution = Zeroizing::new(read_ticket_field::<32>(bytes, &mut cursor)?);
        if cursor != bytes.len() {
            return Err(Error::Malformed(format!(
                "expected {TICKET_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        Ok(Self {
            version,
            difficulty,
            expires_at,
            client_nonce: *client_nonce,
            solution: *solution,
        })
    }
    /// Returns the ticket expiration timestamp if it is representable by `SystemTime`.
    #[must_use]
    pub fn checked_expires_at_time(&self) -> Option<SystemTime> {
        unix_time_from_secs(self.expires_at)
    }
    /// Compute the canonical revocation fingerprint for this ticket payload.
    #[must_use]
    pub fn revocation_fingerprint(&self) -> [u8; 32] {
        compute_ticket_revocation_fingerprint(&self.to_bytes())
    }

    fn zeroize_sensitive_fields(&mut self) {
        self.version.zeroize();
        self.difficulty.zeroize();
        self.expires_at.zeroize();
        self.client_nonce.zeroize();
        self.solution.zeroize();
    }
}
fn read_ticket_byte(bytes: &[u8], cursor: &mut usize) -> Result<u8, Error> {
    let end = (*cursor).checked_add(1).ok_or_else(|| {
        Error::Malformed(format!("expected {TICKET_LEN} bytes, got {}", bytes.len()))
    })?;
    let value = *bytes.get(*cursor).ok_or_else(|| {
        Error::Malformed(format!("expected {TICKET_LEN} bytes, got {}", bytes.len()))
    })?;
    *cursor = end;
    Ok(value)
}
fn read_ticket_field<const N: usize>(bytes: &[u8], cursor: &mut usize) -> Result<[u8; N], Error> {
    let start = *cursor;
    let end = start.checked_add(N).ok_or_else(|| {
        Error::Malformed(format!("expected {TICKET_LEN} bytes, got {}", bytes.len()))
    })?;
    let slice = bytes.get(start..end).ok_or_else(|| {
        Error::Malformed(format!("expected {TICKET_LEN} bytes, got {}", bytes.len()))
    })?;
    let mut out = [0u8; N];
    out.copy_from_slice(slice);
    *cursor = end;
    Ok(out)
}
/// A canonical Argon2 admission ticket envelope signed using ML-DSA-44.
///
/// The signature covers the ticket bytes, relay ID, and mandatory transcript
/// hash. Production consumers must verify the enclosed ticket with
/// `soranet::puzzle`; a signature authenticates the envelope but does not
/// replace verification of the enclosed proof.
#[derive(PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[norito(decode_from_slice)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::soranet::pow::SignedTicket")]
pub struct SignedTicket {
    /// The underlying Argon2 ticket wire structure.
    pub ticket: Ticket,
    /// The relay identifier (32 bytes) that signed this ticket.
    pub relay_id: [u8; 32],
    /// Transcript hash binding the ticket to a specific session.
    pub transcript_hash: [u8; 32],
    /// ML-DSA-44 signature over `(ticket || relay_id || transcript_hash)`.
    pub signature: Vec<u8>,
}
impl fmt::Debug for SignedTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignedTicket")
            .field("ticket", &self.ticket)
            .field("relay_id", &"[REDACTED]")
            .field("transcript_hash", &"[REDACTED]")
            .field("signature", &"[REDACTED]")
            .finish()
    }
}
impl SignedTicket {
    fn zeroize_sensitive_fields(&mut self) {
        self.ticket.zeroize_sensitive_fields();
        self.relay_id.zeroize();
        self.transcript_hash.zeroize();
        clear_sensitive_vec(&mut self.signature);
    }
}
impl Drop for SignedTicket {
    fn drop(&mut self) {
        self.zeroize_sensitive_fields();
    }
}
struct SignedTicketPayload {
    bytes: [u8; SIGNED_TICKET_PAYLOAD_LEN],
}
impl SignedTicketPayload {
    fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    fn zeroize_sensitive_fields(&mut self) {
        self.bytes.zeroize();
    }
}
impl Drop for SignedTicketPayload {
    fn drop(&mut self) {
        self.zeroize_sensitive_fields();
    }
}
impl SignedTicket {
    /// Create a new `SignedTicket` by signing the provided `ticket` and bindings.
    ///
    /// # Errors
    /// Returns [`Error::Signing`] if the ML-DSA operation fails.
    pub fn sign(
        ticket: Ticket,
        relay_id: &[u8; 32],
        transcript_hash: &[u8; 32],
        secret_key: &[u8],
    ) -> Result<Self, Error> {
        Self::validate_ticket_format(&ticket)?;
        MlDsaSuite::MlDsa44
            .validate_secret_key(secret_key)
            .map_err(|err| Error::Signing(format!("ML-DSA secret key is invalid: {err}")))?;
        let payload = Self::build_payload(&ticket, relay_id, transcript_hash);
        let signature =
            sign_mldsa_from_os(MlDsaSuite::MlDsa44, secret_key, &[], payload.as_slice())
                .map_err(|e| Error::Signing(e.to_string()))?;
        Ok(Self {
            ticket,
            relay_id: *relay_id,
            transcript_hash: *transcript_hash,
            signature: signature.into_bytes(),
        })
    }
    /// Decode a signed ticket from a Norito payload.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Malformed`] when the payload fails to parse.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > SIGNED_TICKET_MAX_ENCODED_BYTES_V1 {
            return Err(Error::Malformed(format!(
                "signed ticket length {} exceeds first-release maximum {SIGNED_TICKET_MAX_ENCODED_BYTES_V1}",
                bytes.len()
            )));
        }
        let decoded: Self =
            decode_exact_from_slice_with_limits(bytes, signed_ticket_decode_limits_v1())
                .map_err(|err| Error::Malformed(format!("signed ticket decode failed: {err}")))?;
        Self::validate_ticket_format(&decoded.ticket)?;
        Self::validate_signature_material(&decoded.signature)?;
        Ok(decoded)
    }
    /// Encode the signed ticket using the adaptive Norito codec.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        encode_adaptive(self)
    }
    /// Verify the signature on this ticket against the provided public key.
    ///
    /// # Errors
    /// Returns [`Error::Malformed`] if the signature length is invalid, [`Error::InvalidSignature`]
    /// if verification fails, or [`Error::PostQuantum`] if the key format is invalid.
    pub fn verify(&self, public_key: &[u8]) -> Result<(), Error> {
        Self::validate_ticket_format(&self.ticket)?;
        Self::validate_signature_material(&self.signature)?;
        MlDsaSuite::MlDsa44
            .validate_public_key(public_key)
            .map_err(|err| Error::PostQuantum(err.to_string()))?;
        let payload = Self::build_payload(&self.ticket, &self.relay_id, &self.transcript_hash);
        verify_mldsa(
            MlDsaSuite::MlDsa44,
            public_key,
            &[],
            payload.as_slice(),
            &self.signature,
        )
        .map_err(|e| match e {
            MlDsaError::VerificationFailed => Error::InvalidSignature,
            other => Error::PostQuantum(other.to_string()),
        })
    }
    fn validate_signature_material(signature: &[u8]) -> Result<(), Error> {
        validate_signed_ticket_signature_material(signature).map_err(Error::Malformed)
    }
    fn validate_ticket_format(ticket: &Ticket) -> Result<(), Error> {
        if ticket.version != Ticket::VERSION {
            return Err(Error::UnsupportedVersion(ticket.version));
        }
        ticket
            .checked_expires_at_time()
            .ok_or(Error::ExpiryTimestampOverflow(ticket.expires_at))?;
        Ok(())
    }
    fn build_payload(
        ticket: &Ticket,
        relay_id: &[u8; 32],
        transcript_hash: &[u8; 32],
    ) -> SignedTicketPayload {
        let mut payload = SignedTicketPayload {
            bytes: [0u8; SIGNED_TICKET_PAYLOAD_LEN],
        };
        let mut offset = 0;
        payload.bytes[offset..offset + SIGNING_DOMAIN.len()].copy_from_slice(SIGNING_DOMAIN);
        offset += SIGNING_DOMAIN.len();
        payload.bytes[offset..offset + TICKET_LEN].copy_from_slice(&ticket.to_bytes());
        offset += TICKET_LEN;
        payload.bytes[offset..offset + relay_id.len()].copy_from_slice(relay_id);
        offset += relay_id.len();
        payload.bytes[offset..offset + transcript_hash.len()].copy_from_slice(transcript_hash);
        debug_assert_eq!(offset + transcript_hash.len(), SIGNED_TICKET_PAYLOAD_LEN);
        payload
    }
}
fn signed_ticket_decode_limits_v1() -> DecodeLimits {
    DecodeLimits::new(
        SIGNED_TICKET_MAX_ENCODED_BYTES_V1,
        SIGNED_TICKET_MAX_ENCODED_BYTES_V1,
        SIGNED_TICKET_MAX_ENCODED_BYTES_V1,
        SIGNED_TICKET_MAX_ENCODED_BYTES_V1.saturating_mul(2),
        SIGNED_TICKET_DECODE_MAX_NESTING_DEPTH_V1,
    )
}
/// Limits applied to the revocation store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TicketRevocationStoreLimits {
    /// Maximum number of active fingerprints to retain before failing closed.
    pub max_entries: usize,
    /// Maximum TTL allowed for a revoked ticket relative to insertion time.
    pub max_ttl: Duration,
}
impl TicketRevocationStoreLimits {
    /// Create limits, rejecting zero capacity or zero TTL.
    ///
    /// # Errors
    ///
    /// Returns [`TicketRevocationStoreError`] when `max_entries` is zero or above
    /// the first-release ceiling, or when `max_ttl` is zero.
    pub fn new(max_entries: usize, max_ttl: Duration) -> Result<Self, TicketRevocationStoreError> {
        if max_entries == 0 {
            return Err(TicketRevocationStoreError::CapacityZero);
        }
        if max_entries > TICKET_REVOCATION_STORE_MAX_ENTRIES_V1 {
            return Err(TicketRevocationStoreError::CapacityTooLarge {
                requested: max_entries,
                limit: TICKET_REVOCATION_STORE_MAX_ENTRIES_V1,
            });
        }
        if max_ttl.is_zero() {
            return Err(TicketRevocationStoreError::TtlZero);
        }
        Ok(Self {
            max_entries,
            max_ttl,
        })
    }
    fn max_snapshot_bytes(self) -> usize {
        self.max_entries
            .checked_mul(REVOCATION_SNAPSHOT_ENTRY_LIMIT_BYTES)
            .and_then(|bytes| bytes.checked_add(REVOCATION_SNAPSHOT_BASE_LIMIT_BYTES))
            .expect("hard-bounded revocation capacity fits snapshot envelope")
    }
    fn decode_limits(self) -> DecodeLimits {
        let max_snapshot_bytes = self.max_snapshot_bytes();
        DecodeLimits::new(
            TICKET_REVOCATION_STORE_MAX_ENTRIES_V1,
            max_snapshot_bytes,
            TICKET_REVOCATION_STORE_MAX_ENTRIES_V1.saturating_add(4),
            max_snapshot_bytes.saturating_mul(2),
            REVOCATION_SNAPSHOT_DECODE_MAX_NESTING_DEPTH_V1,
        )
    }
}
/// Status returned when inserting a revoked fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketRevocationInsertStatus {
    /// Fingerprint inserted successfully.
    Accepted,
    /// Fingerprint already existed.
    Duplicate,
    /// Ticket expired before insertion.
    Expired,
    /// Ticket TTL exceeded configured maximum.
    TtlExceeded,
    /// Store is full of active entries and rejected the new entry.
    Capacity,
}
/// Outcome of an insertion attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TicketRevocationInsertOutcome {
    /// Final status.
    pub status: TicketRevocationInsertStatus,
}
impl TicketRevocationInsertOutcome {
    const fn accepted() -> Self {
        Self {
            status: TicketRevocationInsertStatus::Accepted,
        }
    }
    const fn rejected(status: TicketRevocationInsertStatus) -> Self {
        Self { status }
    }
}
/// Errors surfaced by the revocation store.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TicketRevocationStoreError {
    /// Store capacity cannot be zero.
    #[error("revocation store capacity must be greater than zero")]
    CapacityZero,
    /// Store capacity exceeds the first-release hard ceiling.
    #[error("revocation store capacity {requested} exceeds first-release limit {limit}")]
    CapacityTooLarge {
        /// Requested entry count.
        requested: usize,
        /// First-release entry ceiling.
        limit: usize,
    },
    /// TTL bound must be non-zero.
    #[error("revocation store max_ttl must be greater than zero")]
    TtlZero,
    /// A bounded collection could not reserve its configured capacity.
    #[error("revocation store allocation failed while reserving {entries} entries")]
    Allocation {
        /// Number of entries requested from the allocator.
        entries: usize,
    },
    /// Persistent revocation paths must identify a concrete file.
    #[error("revocation store path must not be empty")]
    PathEmpty,
    /// Filesystem error while reading or writing the store.
    #[error("revocation store io error: {0}")]
    Io(String),
    /// Persisted snapshot failed to parse.
    #[error("revocation store parse error: {0}")]
    Parse(String),
    /// Ticket expiry timestamp cannot be represented by `SystemTime`.
    #[error("revocation expiry timestamp {0} overflows system time")]
    ExpiryTimestampOverflow(u64),
}
#[derive(Clone, Copy)]
struct RevokedTicketRecord {
    expires_at: SystemTime,
}
#[derive(Clone, NoritoSerialize, NoritoDeserialize)]
#[norito(decode_from_slice)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::soranet::pow::TicketRevocationSnapshot")]
struct TicketRevocationSnapshot {
    version: u8,
    high_watermark_secs: u64,
    high_watermark_nanos: u32,
    entries: Vec<TicketRevocationSnapshotEntry>,
}
#[derive(Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_crypto::soranet::pow::TicketRevocationSnapshotEntry")]
struct TicketRevocationSnapshotEntry {
    fingerprint: [u8; 32],
    expires_at_secs: u64,
    expires_at_nanos: u32,
}
/// Persistent store for revoked or consumed ticket fingerprints.
///
/// Active entries are never evicted to admit newer entries: once the store is
/// full, insertion fails closed until an entry expires. Persistent instances
/// hold an exclusive sidecar lock so two processes cannot fork replay history.
/// A detected loss of lock custody disables reads and writes until the store is reopened.
/// Mutating operations and rejected insertion decisions durably advance a
/// monotonic clock high-water mark. Read-only queries retain expired records
/// and do not write merely because wall time advanced; after clock rollback, a
/// retained record becomes active again and therefore fails closed.
pub struct TicketRevocationStore {
    limits: TicketRevocationStoreLimits,
    high_watermark: SystemTime,
    records: HashMap<[u8; 32], RevokedTicketRecord>,
    dirty: bool,
    ledger_lock: Option<ExclusiveLedgerLock>,
}
impl fmt::Debug for TicketRevocationStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TicketRevocationStore")
            .field("capacity", &self.limits.max_entries)
            .field("records", &self.records.len())
            .finish_non_exhaustive()
    }
}
impl TicketRevocationStore {
    /// Create an in-memory store with the provided limits.
    ///
    /// # Errors
    /// Returns [`TicketRevocationStoreError`] if the supplied bounds are zero or otherwise invalid.
    pub fn in_memory(
        limits: TicketRevocationStoreLimits,
    ) -> Result<Self, TicketRevocationStoreError> {
        Ok(Self {
            limits: TicketRevocationStoreLimits::new(limits.max_entries, limits.max_ttl)?,
            high_watermark: UNIX_EPOCH,
            records: HashMap::new(),
            dirty: false,
            ledger_lock: None,
        })
    }
    /// Load or create a persistent store at `path`.
    ///
    /// This accepts no ticket, so it neither advances the high-water mark to `now` nor forgets
    /// expired records. Otherwise one start with a clock that is a day ahead would make the store
    /// refuse every ticket for a day after the clock has been corrected.
    ///
    /// The path must be absolute and its parent chain must be custodied by the
    /// process owner or root; snapshots and sidecar locks are owner-private.
    /// Unix enforces owner/mode custody. Windows retains NTFS originals with a private DACL.
    ///
    /// # Errors
    /// Returns [`TicketRevocationStoreError`] if the limits are invalid or the on-disk
    /// snapshot cannot be safely custodied, read, or parsed.
    pub fn load(
        path: impl Into<PathBuf>,
        limits: TicketRevocationStoreLimits,
        now: SystemTime,
    ) -> Result<Self, TicketRevocationStoreError> {
        let limits = TicketRevocationStoreLimits::new(limits.max_entries, limits.max_ttl)?;
        let path = path.into();
        if path.as_os_str().is_empty() {
            return Err(TicketRevocationStoreError::PathEmpty);
        }
        let ledger_lock = ExclusiveLedgerLock::acquire(&path)
            .map_err(|err| TicketRevocationStoreError::Io(err.to_string()))?;
        let mut store = Self {
            limits,
            high_watermark: UNIX_EPOCH,
            records: HashMap::new(),
            dirty: true,
            ledger_lock: Some(ledger_lock),
        };
        store.load_from_disk(now)?;
        Ok(store)
    }
    /// Insert a canonical ticket payload into the store using its expiry.
    ///
    /// # Errors
    /// Propagates [`TicketRevocationStoreError`] when persistence fails while
    /// recording the revocation.
    pub fn revoke_ticket_payload(
        &mut self,
        ticket: &Ticket,
        now: SystemTime,
    ) -> Result<TicketRevocationInsertOutcome, TicketRevocationStoreError> {
        let fingerprint = ticket.revocation_fingerprint();
        let expires_at = ticket.checked_expires_at_time().ok_or(
            TicketRevocationStoreError::ExpiryTimestampOverflow(ticket.expires_at),
        )?;
        self.insert(fingerprint, expires_at, now)
    }
    /// Check if a ticket payload has been revoked and is still within its TTL.
    ///
    /// # Errors
    /// Returns [`TicketRevocationStoreError`] on lost custody or failed persistence.
    pub fn is_ticket_payload_revoked(
        &mut self,
        ticket: &Ticket,
        now: SystemTime,
    ) -> Result<bool, TicketRevocationStoreError> {
        let fingerprint = ticket.revocation_fingerprint();
        self.is_revoked_fingerprint(&fingerprint, now)
    }
    /// How far the latest time that this store has seen lies ahead of `now`.
    ///
    /// The store never goes back in time, because it may have forgotten what expired until then. It
    /// therefore refuses every ticket that expires before that time.
    #[must_use]
    pub fn clock_lead(&self, now: SystemTime) -> Duration {
        self.high_watermark.duration_since(now).unwrap_or_default()
    }
    /// Number of active (non-expired) fingerprints.
    ///
    /// # Errors
    /// Returns [`TicketRevocationStoreError`] on lost custody or failed persistence.
    pub fn len(&mut self, now: SystemTime) -> Result<usize, TicketRevocationStoreError> {
        let effective_now = self.effective_now_for_read(now)?;
        Ok(self
            .records
            .values()
            .filter(|record| !is_expired(record.expires_at, effective_now))
            .count())
    }
    /// Remove expired entries and persist updates.
    ///
    /// # Errors
    /// Returns [`TicketRevocationStoreError`] on lost custody or failed persistence.
    pub fn purge_expired(&mut self, now: SystemTime) -> Result<usize, TicketRevocationStoreError> {
        self.require_owned()?;
        let before = self.records.len();
        let effective_now = self.observe_now(now);
        self.prune_expired_in_memory(effective_now);
        let removed = before.saturating_sub(self.records.len());
        if self.dirty {
            self.persist()?;
        }
        Ok(removed)
    }
    fn require_owned(&mut self) -> Result<(), TicketRevocationStoreError> {
        if let Some(lock) = &mut self.ledger_lock {
            lock.require_owned()
                .map_err(|err| TicketRevocationStoreError::Io(err.to_string()))?;
        }
        Ok(())
    }
    fn insert(
        &mut self,
        fingerprint: [u8; 32],
        expires_at: SystemTime,
        now: SystemTime,
    ) -> Result<TicketRevocationInsertOutcome, TicketRevocationStoreError> {
        self.require_owned()?;
        let effective_now = self.observe_now(now);
        self.prune_expired_in_memory(effective_now);
        if is_expired(expires_at, effective_now) {
            if self.dirty {
                self.persist()?;
            }
            return Ok(TicketRevocationInsertOutcome::rejected(
                TicketRevocationInsertStatus::Expired,
            ));
        }
        if exceeds_ttl(expires_at, effective_now, self.limits.max_ttl) {
            if self.dirty {
                self.persist()?;
            }
            return Ok(TicketRevocationInsertOutcome::rejected(
                TicketRevocationInsertStatus::TtlExceeded,
            ));
        }
        if self.records.contains_key(&fingerprint) {
            if self.dirty {
                self.persist()?;
            }
            return Ok(TicketRevocationInsertOutcome::rejected(
                TicketRevocationInsertStatus::Duplicate,
            ));
        }
        if self.records.len() >= self.limits.max_entries {
            // An unexpired consumption record is a security invariant, not a
            // cache entry. Forgetting one to admit a newer ticket would make
            // the forgotten ticket replayable for the rest of its lifetime.
            if self.dirty {
                self.persist()?;
            }
            return Ok(TicketRevocationInsertOutcome::rejected(
                TicketRevocationInsertStatus::Capacity,
            ));
        }
        if self.records.try_reserve(1).is_err() {
            if self.dirty {
                self.persist()?;
            }
            return Err(TicketRevocationStoreError::Allocation { entries: 1 });
        }
        self.records
            .insert(fingerprint, RevokedTicketRecord { expires_at });
        self.dirty = true;
        self.persist()?;
        Ok(TicketRevocationInsertOutcome::accepted())
    }
    fn is_revoked_fingerprint(
        &mut self,
        fingerprint: &[u8; 32],
        now: SystemTime,
    ) -> Result<bool, TicketRevocationStoreError> {
        let effective_now = self.effective_now_for_read(now)?;
        Ok(self
            .records
            .get(fingerprint)
            .is_some_and(|record| !is_expired(record.expires_at, effective_now)))
    }
    fn load_from_disk(&mut self, now: SystemTime) -> Result<(), TicketRevocationStoreError> {
        let Some(ledger_lock) = &self.ledger_lock else {
            return Ok(());
        };
        let bytes = match read_optional_bounded_regular_file(
            ledger_lock.custody(),
            self.limits.max_snapshot_bytes(),
            "ticket revocation snapshot",
        ) {
            Ok(Some(bytes)) => bytes,
            // Materialise the empty ledger immediately so startup validates
            // that replay state is actually durable before serving clients.
            Ok(None) => return self.persist(),
            Err(err) => return Err(TicketRevocationStoreError::Io(err.to_string())),
        };
        if bytes.is_empty() {
            return Err(TicketRevocationStoreError::Parse(
                "revocation snapshot is empty".to_owned(),
            ));
        }
        let snapshot: TicketRevocationSnapshot =
            decode_canonical_with_limits(&bytes, self.limits.decode_limits())
                .map_err(|err| TicketRevocationStoreError::Parse(err.to_string()))?;
        drop(bytes);
        if snapshot.version != REVOCATION_SNAPSHOT_VERSION_V1 {
            return Err(TicketRevocationStoreError::Parse(format!(
                "unsupported revocation snapshot version {}",
                snapshot.version
            )));
        }
        let persisted_high_watermark = decode_revocation_timestamp(
            snapshot.high_watermark_secs,
            snapshot.high_watermark_nanos,
            "revocation high-water timestamp",
        )?;
        self.high_watermark = persisted_high_watermark;
        let effective_now = self.high_watermark.max(now);
        if snapshot.entries.len() > self.limits.max_entries {
            return Err(TicketRevocationStoreError::Parse(
                "revocation snapshot exceeds capacity".to_owned(),
            ));
        }
        if snapshot.entries.windows(2).any(|pair| {
            revocation_snapshot_entry_order(&pair[0], &pair[1]) != std::cmp::Ordering::Less
        }) {
            return Err(TicketRevocationStoreError::Parse(
                "revocation snapshot entries are not in strict canonical order".to_owned(),
            ));
        }
        self.records
            .try_reserve(snapshot.entries.len())
            .map_err(|_| TicketRevocationStoreError::Allocation {
                entries: snapshot.entries.len(),
            })?;
        for entry in snapshot.entries {
            let expires_at = decode_revocation_timestamp(
                entry.expires_at_secs,
                entry.expires_at_nanos,
                "revocation expiry timestamp",
            )?;
            if self
                .records
                .insert(entry.fingerprint, RevokedTicketRecord { expires_at })
                .is_some()
            {
                return Err(TicketRevocationStoreError::Parse(
                    "duplicate revocation fingerprint in snapshot".to_owned(),
                ));
            }
            if !is_expired(expires_at, effective_now)
                && exceeds_ttl(expires_at, effective_now, self.limits.max_ttl)
            {
                return Err(TicketRevocationStoreError::Parse(format!(
                    "active revocation expiry exceeds configured max_ttl of {:?}",
                    self.limits.max_ttl
                )));
            }
        }
        self.persist()
    }
    fn prune_expired_in_memory(&mut self, now: SystemTime) {
        let previous_len = self.records.len();
        self.records
            .retain(|_, record| !is_expired(record.expires_at, now));
        self.dirty |= self.records.len() != previous_len;
    }
    fn observe_now(&mut self, now: SystemTime) -> SystemTime {
        if now > self.high_watermark {
            self.high_watermark = now;
            self.dirty = true;
        }
        self.high_watermark
    }
    fn effective_now_for_read(
        &mut self,
        now: SystemTime,
    ) -> Result<SystemTime, TicketRevocationStoreError> {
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
    fn persist(&mut self) -> Result<(), TicketRevocationStoreError> {
        let Some(ledger_lock) = &mut self.ledger_lock else {
            self.dirty = false;
            return Ok(());
        };
        let mut entries = Vec::new();
        entries.try_reserve_exact(self.records.len()).map_err(|_| {
            TicketRevocationStoreError::Allocation {
                entries: self.records.len(),
            }
        })?;
        for (fingerprint, record) in &self.records {
            let (expires_at_secs, expires_at_nanos) =
                encode_revocation_timestamp(record.expires_at, "revocation expiry timestamp")?;
            entries.push(TicketRevocationSnapshotEntry {
                fingerprint: *fingerprint,
                expires_at_secs,
                expires_at_nanos,
            });
        }
        entries.sort_by(revocation_snapshot_entry_order);
        let (high_watermark_secs, high_watermark_nanos) =
            encode_revocation_timestamp(self.high_watermark, "revocation high-water timestamp")?;
        let snapshot = TicketRevocationSnapshot {
            version: REVOCATION_SNAPSHOT_VERSION_V1,
            high_watermark_secs,
            high_watermark_nanos,
            entries,
        };
        let tmp = create_temporary_direct_regular_file(
            ledger_lock.custody(),
            "temporary ticket revocation snapshot",
        )
        .map_err(|err| TicketRevocationStoreError::Io(err.to_string()))?;
        let mut bounded = BoundedWriter::new(
            tmp,
            self.limits.max_snapshot_bytes(),
            "ticket revocation snapshot",
        );
        norito::core::write_canonical_to_writer(&snapshot, &mut bounded)
            .map_err(|err| TicketRevocationStoreError::Io(err.to_string()))?;
        let tmp = bounded.into_inner();
        tmp.as_file()
            .sync_all()
            .map_err(|err| TicketRevocationStoreError::Io(err.to_string()))?;
        ledger_lock
            .publish(tmp, "ticket revocation snapshot")
            .map_err(|err| TicketRevocationStoreError::Io(err.to_string()))?;
        self.dirty = false;
        Ok(())
    }
}
fn revocation_snapshot_entry_order(
    left: &TicketRevocationSnapshotEntry,
    right: &TicketRevocationSnapshotEntry,
) -> std::cmp::Ordering {
    left.expires_at_secs
        .cmp(&right.expires_at_secs)
        .then_with(|| left.expires_at_nanos.cmp(&right.expires_at_nanos))
        .then_with(|| left.fingerprint.cmp(&right.fingerprint))
}
fn decode_revocation_timestamp(
    seconds: u64,
    nanos: u32,
    label: &str,
) -> Result<SystemTime, TicketRevocationStoreError> {
    if nanos >= 1_000_000_000 {
        return Err(TicketRevocationStoreError::Parse(format!(
            "{label} has noncanonical nanoseconds {nanos}"
        )));
    }
    UNIX_EPOCH
        .checked_add(Duration::new(seconds, nanos))
        .ok_or_else(|| TicketRevocationStoreError::Parse(format!("{label} overflows system time")))
}
fn encode_revocation_timestamp(
    timestamp: SystemTime,
    label: &str,
) -> Result<(u64, u32), TicketRevocationStoreError> {
    let duration = timestamp.duration_since(UNIX_EPOCH).map_err(|_| {
        TicketRevocationStoreError::Parse(format!("{label} predates the Unix epoch"))
    })?;
    Ok((duration.as_secs(), duration.subsec_nanos()))
}
/// Errors surfaced while validating tickets.
#[derive(Debug, Error)]
pub enum Error {
    /// Ticket payload failed to parse.
    #[error("malformed pow ticket: {0}")]
    Malformed(String),
    /// Ticket uses an unsupported version.
    #[error("unsupported pow ticket version {0}")]
    UnsupportedVersion(u8),
    /// Ticket expiry timestamp cannot be represented by `SystemTime`.
    #[error("pow ticket expiry timestamp {0} overflows system time")]
    ExpiryTimestampOverflow(u64),
    /// Signed ticket bound to a different relay than the verifier expects.
    #[error("pow ticket relay mismatch")]
    RelayMismatch,
    /// Signed ticket transcript hash did not match the verifier binding.
    #[error("pow ticket transcript mismatch")]
    TranscriptMismatch,
    /// Signed ticket has already been used or revoked.
    #[error("pow ticket replay detected")]
    Replay,
    /// ML-DSA signature verification failed.
    #[error("ticket signature invalid")]
    InvalidSignature,
    /// Signing operation failed.
    #[error("signing failed: {0}")]
    Signing(String),
    /// Post-quantum crypto error.
    #[error("pq crypto error: {0}")]
    PostQuantum(String),
    /// Revocation store failed to accept or load the entry.
    #[error("revocation store error: {0}")]
    RevocationStore(String),
}
fn unix_time_from_secs(secs: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}
fn validate_signed_ticket_signature_material(signature: &[u8]) -> Result<(), String> {
    let expected = MlDsaSuite::MlDsa44.signature_len();
    if signature.len() != expected {
        return Err(format!(
            "signed ticket signature must be {expected} bytes, got {}",
            signature.len()
        ));
    }
    if signature.iter().all(|&byte| byte == 0) {
        return Err("signed ticket signature must not be all zero".to_owned());
    }
    Ok(())
}
fn compute_ticket_revocation_fingerprint(ticket: &TicketBytes) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(REVOCATION_DOMAIN);
    hasher.update(ticket.as_ref());
    hasher.finalize().into()
}
fn is_expired(expires_at: SystemTime, now: SystemTime) -> bool {
    expires_at
        .duration_since(now)
        .map_or(true, |remaining| remaining.is_zero())
}
fn exceeds_ttl(expires_at: SystemTime, now: SystemTime, max_ttl: Duration) -> bool {
    expires_at
        .duration_since(now)
        .map_or(true, |ttl| ttl > max_ttl)
}
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    const RELAY_A: [u8; 32] = [0xCC; 32];
    const TRANSCRIPT: [u8; 32] = [0xEE; 32];
    fn ticket_with_expiry(expires_at: u64, nonce: u8) -> Ticket {
        Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at,
            client_nonce: [nonce; 32],
            solution: [nonce.wrapping_add(1); 32],
        }
    }
    fn signed_ticket_with_expiry(expires_at: u64, signature_byte: u8) -> SignedTicket {
        SignedTicket {
            ticket: ticket_with_expiry(expires_at, signature_byte),
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: vec![signature_byte; MlDsaSuite::MlDsa44.signature_len()],
        }
    }
    fn write_revocation_snapshot(
        path: &std::path::Path,
        mut entries: Vec<TicketRevocationSnapshotEntry>,
    ) {
        entries.sort_by(revocation_snapshot_entry_order);
        let snapshot = TicketRevocationSnapshot {
            version: REVOCATION_SNAPSHOT_VERSION_V1,
            high_watermark_secs: 0,
            high_watermark_nanos: 0,
            entries,
        };
        let bytes = to_bytes(&snapshot).expect("encode revocation snapshot");
        write_private_test_file(path, &bytes);
    }
    use crate::soranet::snapshot_file::write_private_test_file;
    #[test]
    fn ticket_debug_redacts_bearer_proof_material() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 7,
            expires_at: 1_700_000_123,
            client_nonce: [17; 32],
            solution: [34; 32],
        };

        let rendered = format!("{ticket:?}");
        assert!(rendered.contains("version: 1"));
        assert!(rendered.contains("difficulty: 7"));
        assert!(rendered.contains("expires_at: 1700000123"));
        assert_eq!(rendered.matches("[REDACTED]").count(), 2);
        assert!(!rendered.contains("17, 17, 17"));
        assert!(!rendered.contains("34, 34, 34"));
    }
    #[test]
    fn ticket_drop_path_zeroizes_bearer_proof_material() {
        assert!(std::mem::needs_drop::<Ticket>());
        let mut ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 7,
            expires_at: 1_700_000_123,
            client_nonce: [17; 32],
            solution: [34; 32],
        };

        ticket.zeroize_sensitive_fields();

        assert_eq!(ticket.version, 0);
        assert_eq!(ticket.difficulty, 0);
        assert_eq!(ticket.expires_at, 0);
        assert_eq!(ticket.client_nonce, [0; 32]);
        assert_eq!(ticket.solution, [0; 32]);
    }
    #[test]
    fn serialized_ticket_owner_redacts_and_scrubs() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 7,
            expires_at: 1_700_000_123,
            client_nonce: [17; 32],
            solution: [34; 32],
        };
        let mut bytes = ticket.to_bytes();
        assert!(std::mem::needs_drop::<TicketBytes>());
        assert!(bytes.iter().any(|byte| *byte != 0));
        assert_eq!(format!("{bytes:?}"), "TicketBytes(<redacted>)");
        bytes.clear();
        assert!(bytes.iter().all(|byte| *byte == 0));
    }
    #[test]
    fn signed_ticket_debug_redacts_every_bearer_binding() {
        let signed = SignedTicket {
            ticket: Ticket {
                version: Ticket::VERSION,
                difficulty: 7,
                expires_at: 1_700_000_123,
                client_nonce: [17; 32],
                solution: [34; 32],
            },
            relay_id: [51; 32],
            transcript_hash: [68; 32],
            signature: vec![85; MlDsaSuite::MlDsa44.signature_len()],
        };

        let rendered = format!("{signed:?}");
        assert!(rendered.contains("SignedTicket"));
        assert_eq!(rendered.matches("[REDACTED]").count(), 5);
        for raw_prefix in [
            "17, 17, 17",
            "34, 34, 34",
            "51, 51, 51",
            "68, 68, 68",
            "85, 85, 85",
        ] {
            assert!(
                !rendered.contains(raw_prefix),
                "debug output exposed bearer material: {rendered}"
            );
        }
    }
    #[test]
    #[allow(unsafe_code)]
    fn signed_ticket_drop_path_zeroizes_owned_bearer_material() {
        assert!(std::mem::needs_drop::<SignedTicket>());
        let signature_len = MlDsaSuite::MlDsa44.signature_len();
        let mut signature = Vec::with_capacity(signature_len + 32);
        let signature_capacity = signature.capacity();
        signature.resize(signature_capacity, 85);
        signature.truncate(signature_len);
        let mut signed = SignedTicket {
            ticket: Ticket {
                version: Ticket::VERSION,
                difficulty: 7,
                expires_at: 1_700_000_123,
                client_nonce: [17; 32],
                solution: [34; 32],
            },
            relay_id: [51; 32],
            transcript_hash: [68; 32],
            signature,
        };

        signed.zeroize_sensitive_fields();

        assert_eq!(signed.ticket.version, 0);
        assert_eq!(signed.ticket.difficulty, 0);
        assert_eq!(signed.ticket.expires_at, 0);
        assert_eq!(signed.ticket.client_nonce, [0; 32]);
        assert_eq!(signed.ticket.solution, [0; 32]);
        assert_eq!(signed.relay_id, [0; 32]);
        assert_eq!(signed.transcript_hash, [0; 32]);
        assert!(signed.signature.is_empty());
        assert_eq!(signed.signature.capacity(), signature_capacity);
        // SAFETY: `zeroize_sensitive_fields` initializes and wipes every byte
        // through the vector's capacity immediately before clearing its length.
        unsafe { signed.signature.set_len(signature_capacity) };
        assert!(signed.signature.iter().all(|byte| *byte == 0));
        signed.signature.clear();
    }
    #[test]
    fn signed_ticket_signing_payload_drop_path_zeroizes_staging_bytes() {
        assert!(std::mem::needs_drop::<SignedTicketPayload>());
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 7,
            expires_at: 1_700_000_123,
            client_nonce: [17; 32],
            solution: [34; 32],
        };
        let mut payload = SignedTicket::build_payload(&ticket, &[51; 32], &[68; 32]);
        assert!(payload.bytes.iter().any(|byte| *byte != 0));

        payload.zeroize_sensitive_fields();

        assert!(payload.bytes.iter().all(|byte| *byte == 0));
    }
    #[test]
    fn admission_transcript_commits_to_exact_client_hello() {
        let client_hello = b"\x01soranet-client-hello\x01resume-binding-a";
        let transcript = derive_admission_transcript(client_hello);
        let mut expected = Hasher::new();
        expected.update(ADMISSION_TRANSCRIPT_DOMAIN);
        let length = u64::try_from(client_hello.len()).expect("test hello length fits in u64");
        expected.update(&length.to_be_bytes());
        expected.update(client_hello);
        assert_eq!(transcript, *expected.finalize().as_bytes());
        assert_eq!(transcript, derive_admission_transcript(client_hello));
        let mut substituted = client_hello.to_vec();
        *substituted.last_mut().expect("non-empty client hello") ^= 1;
        assert_ne!(transcript, derive_admission_transcript(&substituted));
        assert_ne!(transcript, derive_admission_transcript(&[]));
    }
    #[test]
    fn ticket_binding_commitment_is_domain_separated_and_binds_every_field() {
        let descriptor = [0x11; 32];
        let relay = [0x22; 32];
        let transcript = [0x33; 32];
        let commitment = ticket_binding_commitment(&descriptor, &relay, &transcript);

        let mut expected = Hasher::new();
        expected.update(TICKET_BINDING_DOMAIN);
        for field in [
            descriptor.as_slice(),
            relay.as_slice(),
            transcript.as_slice(),
        ] {
            expected.update(&(field.len() as u64).to_be_bytes());
            expected.update(field);
        }
        assert_eq!(commitment, *expected.finalize().as_bytes());

        let changed_descriptor = [0x12; 32];
        let changed_relay = [0x23; 32];
        let changed_transcript = [0x34; 32];
        assert_ne!(
            commitment,
            ticket_binding_commitment(&changed_descriptor, &relay, &transcript)
        );
        assert_ne!(
            commitment,
            ticket_binding_commitment(&descriptor, &changed_relay, &transcript)
        );
        assert_ne!(
            commitment,
            ticket_binding_commitment(&descriptor, &relay, &changed_transcript)
        );
    }
    #[test]
    fn revocation_fingerprint_matches_canonical_contiguous_layout() {
        let client_nonce = [0x44; 32];
        let expires_at = 1_700_000_123_u64;
        let solution = [0x55; 32];
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at,
            client_nonce,
            solution,
        };
        let ticket_bytes = ticket.to_bytes();
        let mut expected_revocation_input =
            Vec::with_capacity(REVOCATION_DOMAIN.len() + ticket_bytes.len());
        expected_revocation_input.extend_from_slice(REVOCATION_DOMAIN);
        expected_revocation_input.extend_from_slice(&ticket_bytes);
        let expected_revocation: [u8; 32] = blake3::hash(&expected_revocation_input).into();
        assert_eq!(
            compute_ticket_revocation_fingerprint(&ticket_bytes),
            expected_revocation
        );
    }
    #[test]
    fn revocation_limits_require_positive_bounds() {
        assert!(
            TicketRevocationStoreLimits::new(0, Duration::from_secs(1)).is_err(),
            "capacity must be non-zero"
        );
        assert!(
            TicketRevocationStoreLimits::new(1, Duration::ZERO).is_err(),
            "max ttl must be non-zero"
        );
        assert!(
            TicketRevocationStoreLimits::new(
                TICKET_REVOCATION_STORE_MAX_ENTRIES_V1,
                Duration::from_secs(1),
            )
            .is_ok(),
            "the exact first-release ceiling must be accepted"
        );
        assert_eq!(
            TicketRevocationStoreLimits::new(
                TICKET_REVOCATION_STORE_MAX_ENTRIES_V1 + 1,
                Duration::from_secs(1),
            )
            .expect_err("capacity above the first-release ceiling"),
            TicketRevocationStoreError::CapacityTooLarge {
                requested: TICKET_REVOCATION_STORE_MAX_ENTRIES_V1 + 1,
                limit: TICKET_REVOCATION_STORE_MAX_ENTRIES_V1,
            }
        );
        assert_eq!(
            TicketRevocationStore::load(
                PathBuf::new(),
                TicketRevocationStoreLimits::new(1, Duration::from_secs(1)).expect("limits"),
                UNIX_EPOCH,
            )
            .expect_err("empty persistent path"),
            TicketRevocationStoreError::PathEmpty
        );
    }
    #[test]
    fn ticket_round_trip() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 5,
            expires_at: 1_700_000_090,
            client_nonce: [0x11; 32],
            solution: [0x22; 32],
        };
        let bytes = ticket.to_bytes();
        let parsed = Ticket::parse(&bytes).expect("parse");
        assert_eq!(ticket, parsed);
    }
    #[test]
    fn checked_ticket_expiry_rejects_unrepresentable_timestamp() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: u64::MAX,
            client_nonce: [0u8; 32],
            solution: [0u8; 32],
        };
        assert!(ticket.checked_expires_at_time().is_none());
    }
    #[test]
    fn rejects_unsupported_ticket_version() {
        let mut bytes = [0u8; TICKET_LEN];
        bytes[0] = Ticket::VERSION + 1;
        let err = Ticket::parse(&bytes).expect_err("unsupported version should fail");
        assert!(matches!(err, Error::UnsupportedVersion(_)));
    }
    #[test]
    fn rejects_bad_length() {
        let err = Ticket::parse(&[0u8; 10]).expect_err("should fail");
        assert!(matches!(err, Error::Malformed(_)));
    }
    #[test]
    fn ticket_parse_rejects_truncated_prefixes_without_panic() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 1_700_000_120,
            client_nonce: [0x11; 32],
            solution: [0x22; 32],
        };
        let bytes = ticket.to_bytes();
        for len in 0..TICKET_LEN {
            let err = Ticket::parse(&bytes[..len])
                .expect_err("truncated ticket prefix should fail closed");
            assert!(matches!(err, Error::Malformed(_)));
        }
    }
    #[test]
    fn ticket_parse_rejects_unrepresentable_expiry() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: u64::MAX,
            client_nonce: [0x11; 32],
            solution: [0x22; 32],
        };
        let err = Ticket::parse(&ticket.to_bytes())
            .expect_err("unrepresentable expiry must fail at ticket parse time");
        assert!(matches!(err, Error::ExpiryTimestampOverflow(u64::MAX)));
    }
    #[test]
    fn ticket_field_readers_reject_overflowed_offsets_without_advancing() {
        let mut byte_cursor = usize::MAX;
        let err = read_ticket_byte(&[], &mut byte_cursor)
            .expect_err("overflowed byte cursor should fail closed");
        assert!(matches!(err, Error::Malformed(_)));
        assert_eq!(byte_cursor, usize::MAX);
        let mut field_cursor = usize::MAX;
        let err = read_ticket_field::<8>(&[], &mut field_cursor)
            .expect_err("overflowed field cursor should fail closed");
        assert!(matches!(err, Error::Malformed(_)));
        assert_eq!(field_cursor, usize::MAX);
    }
    #[test]
    fn signed_ticket_roundtrip() {
        use soranet_pq::generate_mldsa_keypair_from_os as generate_mldsa_keypair;
        let kp = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("keygen");
        let ticket = Ticket {
            version: 1,
            difficulty: 5,
            expires_at: 100,
            client_nonce: [0x11; 32],
            solution: [0x22; 32],
        };
        let relay_id = [0x33; 32];
        let transcript = [0x44; 32];
        let signed =
            SignedTicket::sign(ticket, &relay_id, &transcript, kp.secret_key()).expect("sign");
        signed.verify(kp.public_key()).expect("verify");
        let encoded = signed.encode();
        // Tamper with ticket
        let mut tampered = SignedTicket::decode(&encoded).expect("decode tamper fixture");
        tampered.ticket.difficulty = 0;
        tampered
            .verify(kp.public_key())
            .expect_err("tampered ticket");
        // Tamper with relay_id
        let mut tampered_relay = SignedTicket::decode(&encoded).expect("decode relay fixture");
        tampered_relay.relay_id[0] ^= 0xFF;
        tampered_relay
            .verify(kp.public_key())
            .expect_err("tampered relay");
    }
    #[test]
    fn signed_and_unsigned_forms_share_one_replay_identity() {
        use soranet_pq::generate_mldsa_keypair_from_os as generate_mldsa_keypair;

        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("keygen");
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 10_120,
            client_nonce: [0x11; 32],
            solution: [0x22; 32],
        };
        let fingerprint = ticket.revocation_fingerprint();
        let ticket_bytes = ticket.to_vec();
        let signed_a = SignedTicket::sign(
            Ticket::parse(&ticket_bytes).expect("decode first presentation"),
            &RELAY_A,
            &TRANSCRIPT,
            keypair.secret_key(),
        )
        .expect("sign first presentation");
        let signed_b = SignedTicket::sign(
            Ticket::parse(&ticket_bytes).expect("decode second presentation"),
            &RELAY_A,
            &TRANSCRIPT,
            keypair.secret_key(),
        )
        .expect("re-sign same ticket");
        assert_ne!(
            signed_a.signature, signed_b.signature,
            "ML-DSA re-signing fixture must exercise distinct randomized signatures"
        );

        assert_eq!(signed_a.ticket.revocation_fingerprint(), fingerprint);
        assert_eq!(signed_b.ticket.revocation_fingerprint(), fingerprint);
        assert_eq!(
            signed_a.ticket.revocation_fingerprint(),
            signed_b.ticket.revocation_fingerprint(),
            "randomized re-signing must not mint a fresh replay identity"
        );

        let distinct = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 10_120,
            client_nonce: [0x11; 32],
            solution: [0x23; 32],
        };
        assert_ne!(fingerprint, distinct.revocation_fingerprint());

        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let limits =
            TicketRevocationStoreLimits::new(4, Duration::from_secs(300)).expect("replay limits");
        let mut signed_first = TicketRevocationStore::in_memory(limits).expect("store");
        assert_eq!(
            signed_first
                .revoke_ticket_payload(&signed_a.ticket, now)
                .expect("consume signed form")
                .status,
            TicketRevocationInsertStatus::Accepted
        );
        assert_eq!(
            signed_first
                .revoke_ticket_payload(&ticket, now)
                .expect("consume unsigned form")
                .status,
            TicketRevocationInsertStatus::Duplicate
        );

        let mut unsigned_first = TicketRevocationStore::in_memory(limits).expect("store");
        assert_eq!(
            unsigned_first
                .revoke_ticket_payload(&ticket, now)
                .expect("consume unsigned form")
                .status,
            TicketRevocationInsertStatus::Accepted
        );
        assert_eq!(
            unsigned_first
                .revoke_ticket_payload(&signed_b.ticket, now)
                .expect("consume re-signed form")
                .status,
            TicketRevocationInsertStatus::Duplicate
        );
    }
    #[test]
    fn signed_ticket_payload_matches_canonical_contiguous_layout() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 7,
            expires_at: 1_700_000_600,
            client_nonce: [0x11; 32],
            solution: [0x22; 32],
        };
        let relay_id = [0x33; 32];
        let transcript = [0x44; 32];
        let payload = SignedTicket::build_payload(&ticket, &relay_id, &transcript);
        let mut expected =
            Vec::with_capacity(SIGNING_DOMAIN.len() + TICKET_LEN + relay_id.len() + 32);
        expected.extend_from_slice(SIGNING_DOMAIN);
        expected.extend_from_slice(&ticket.to_bytes());
        expected.extend_from_slice(&relay_id);
        expected.extend_from_slice(&transcript);
        assert_eq!(payload.as_slice(), expected.as_slice());
        assert_eq!(payload.as_slice().len(), SIGNED_TICKET_PAYLOAD_LEN);
    }
    #[test]
    fn signed_ticket_encode_decode_roundtrip() {
        use soranet_pq::generate_mldsa_keypair_from_os as generate_mldsa_keypair;
        let kp = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("keygen");
        let ticket = Ticket {
            version: 1,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket::sign(ticket, &RELAY_A, &TRANSCRIPT, kp.secret_key())
            .expect("sign ticket");
        let encoded = signed.encode();
        let decoded = SignedTicket::decode(&encoded).expect("decode");
        assert_eq!(decoded, signed);
        let err = SignedTicket::decode(&[]).expect_err("empty payload should fail");
        assert!(matches!(err, Error::Malformed(_)));
    }
    #[test]
    fn signed_ticket_decode_rejects_trailing_and_oversized_input() {
        let ticket = signed_ticket_with_expiry(1_700_000_600, 0xA5);
        let mut trailing = ticket.encode();
        trailing.push(0);
        let error = SignedTicket::decode(&trailing)
            .expect_err("bare signed-ticket decoding must consume every byte");
        assert!(matches!(error, Error::Malformed(_)));

        let oversized = vec![0_u8; SIGNED_TICKET_MAX_ENCODED_BYTES_V1 + 1];
        let error = SignedTicket::decode(&oversized)
            .expect_err("oversized input must fail before Norito decoding");
        assert!(
            matches!(&error, Error::Malformed(message) if message.contains("first-release maximum")),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn signed_ticket_decode_rejects_payload_without_transcript() {
        #[derive(NoritoSerialize)]
        struct SignedTicketWithoutTranscript {
            ticket: Ticket,
            relay_id: [u8; 32],
            transcript_hash: Option<[u8; 32]>,
            signature: Vec<u8>,
        }
        let payload = SignedTicketWithoutTranscript {
            ticket: Ticket {
                version: Ticket::VERSION,
                difficulty: 1,
                expires_at: 1_700_000_600,
                client_nonce: [0x11; 32],
                solution: [0x22; 32],
            },
            relay_id: RELAY_A,
            transcript_hash: None,
            signature: vec![0x33; MlDsaSuite::MlDsa44.signature_len()],
        };
        let encoded = encode_adaptive(&payload);
        let err = SignedTicket::decode(&encoded)
            .expect_err("first-release signed tickets require a transcript field");
        assert!(matches!(err, Error::Malformed(_)));
    }
    #[test]
    fn signed_ticket_decode_rejects_unsupported_version() {
        let ticket = Ticket {
            version: Ticket::VERSION + 1,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket {
            ticket,
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: vec![0x11],
        };
        let encoded = signed.encode();
        let err = SignedTicket::decode(&encoded).expect_err("unsupported version should fail");
        assert!(matches!(err, Error::UnsupportedVersion(_)));
    }
    #[test]
    fn signed_ticket_decode_rejects_invalid_signature_length() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket {
            ticket,
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: vec![0x11; MlDsaSuite::MlDsa44.signature_len() + 1],
        };
        let encoded = signed.encode();
        let err = SignedTicket::decode(&encoded).expect_err("invalid signature length should fail");
        match err {
            Error::Malformed(message) => {
                assert!(message.contains("signature"));
                assert!(message.contains("bytes"));
            }
            other => panic!("expected malformed signature length, got {other:?}"),
        }
    }
    #[test]
    fn signed_ticket_decode_rejects_all_zero_signature_material() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket {
            ticket,
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: vec![0u8; MlDsaSuite::MlDsa44.signature_len()],
        };
        let encoded = signed.encode();
        let err = SignedTicket::decode(&encoded).expect_err("all-zero signature should fail");
        match err {
            Error::Malformed(message) => assert!(message.contains("all zero")),
            other => panic!("expected malformed all-zero signature, got {other:?}"),
        }
    }
    #[test]
    fn signed_ticket_decode_rejects_unrepresentable_expiry_before_signature_preflight() {
        let signed = SignedTicket {
            ticket: Ticket {
                version: Ticket::VERSION,
                difficulty: 0,
                expires_at: u64::MAX,
                client_nonce: [0xAA; 32],
                solution: [0xBB; 32],
            },
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: Vec::new(),
        };
        let encoded = signed.encode();
        let err = SignedTicket::decode(&encoded)
            .expect_err("unrepresentable expiry must fail before signature preflight");
        assert!(matches!(err, Error::ExpiryTimestampOverflow(u64::MAX)));
    }
    #[test]
    fn signed_ticket_verify_rejects_unrepresentable_expiry_before_signature_preflight() {
        let signed = SignedTicket {
            ticket: Ticket {
                version: Ticket::VERSION,
                difficulty: 0,
                expires_at: u64::MAX,
                client_nonce: [0xAA; 32],
                solution: [0xBB; 32],
            },
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: Vec::new(),
        };
        let err = signed
            .verify(&[])
            .expect_err("unrepresentable expiry must fail before signature preflight");
        assert!(matches!(err, Error::ExpiryTimestampOverflow(u64::MAX)));
    }
    #[test]
    fn signed_ticket_verify_rejects_invalid_signature_length_before_backend() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket {
            ticket,
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: vec![0x11; MlDsaSuite::MlDsa44.signature_len() - 1],
        };
        let err = signed
            .verify(&[])
            .expect_err("invalid signature length should fail before key validation");
        match err {
            Error::Malformed(message) => {
                assert!(message.contains("signature"));
                assert!(message.contains("bytes"));
            }
            other => panic!("expected malformed signature length, got {other:?}"),
        }
    }
    #[test]
    fn signed_ticket_verify_rejects_all_zero_signature_before_backend() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket {
            ticket,
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: vec![0u8; MlDsaSuite::MlDsa44.signature_len()],
        };
        let err = signed
            .verify(&[])
            .expect_err("all-zero signature should fail before key validation");
        match err {
            Error::Malformed(message) => assert!(message.contains("all zero")),
            other => panic!("expected malformed all-zero signature, got {other:?}"),
        }
    }
    #[test]
    fn signed_ticket_verify_rejects_unsupported_version_before_signature_preflight() {
        let ticket = Ticket {
            version: Ticket::VERSION + 1,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket {
            ticket,
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: Vec::new(),
        };
        let err = signed
            .verify(&[])
            .expect_err("unsupported version must fail before signature checks");
        assert!(matches!(err, Error::UnsupportedVersion(_)));
    }
    #[test]
    fn signed_ticket_sign_rejects_unsupported_version_before_secret_key_preflight() {
        let ticket = Ticket {
            version: Ticket::VERSION + 1,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let err = SignedTicket::sign(ticket, &RELAY_A, &TRANSCRIPT, &[])
            .expect_err("unsupported version must fail before secret-key validation");
        assert!(matches!(err, Error::UnsupportedVersion(_)));
    }
    #[test]
    fn signed_ticket_sign_rejects_unrepresentable_expiry_before_secret_key_preflight() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: u64::MAX,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let err = SignedTicket::sign(ticket, &RELAY_A, &TRANSCRIPT, &[])
            .expect_err("unrepresentable expiry must fail before secret-key validation");
        assert!(matches!(err, Error::ExpiryTimestampOverflow(u64::MAX)));
    }
    #[test]
    fn signed_ticket_sign_rejects_invalid_secret_key_length_before_backend() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let err = SignedTicket::sign(ticket, &RELAY_A, &TRANSCRIPT, &[])
            .expect_err("invalid secret key length must fail before signing");
        match err {
            Error::Signing(message) => {
                assert!(
                    message.contains("secret key"),
                    "unexpected error: {message}"
                );
            }
            other => panic!("expected signing key length error, got {other:?}"),
        }
    }
    #[test]
    fn signed_ticket_sign_rejects_all_zero_secret_key_material_before_backend() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let secret_key = vec![0u8; MlDsaSuite::MlDsa44.secret_key_len()];
        let err = SignedTicket::sign(ticket, &RELAY_A, &TRANSCRIPT, &secret_key)
            .expect_err("all-zero secret key must fail before signing");
        match err {
            Error::Signing(message) => {
                assert!(message.contains("all zero"), "unexpected error: {message}");
            }
            other => panic!("expected all-zero secret key error, got {other:?}"),
        }
    }
    #[test]
    fn signed_ticket_verify_rejects_invalid_public_key_length_before_backend() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket {
            ticket,
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: vec![0x11; MlDsaSuite::MlDsa44.signature_len()],
        };
        let err = signed
            .verify(&[])
            .expect_err("invalid public key length must fail before backend verification");
        match err {
            Error::PostQuantum(message) => {
                assert!(
                    message.contains("public key"),
                    "unexpected error: {message}"
                );
            }
            other => panic!("expected public key length error, got {other:?}"),
        }
    }
    #[test]
    fn signed_ticket_verify_rejects_all_zero_public_key_material_before_backend() {
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 123,
            client_nonce: [0xAA; 32],
            solution: [0xBB; 32],
        };
        let signed = SignedTicket {
            ticket,
            relay_id: RELAY_A,
            transcript_hash: TRANSCRIPT,
            signature: vec![0x11; MlDsaSuite::MlDsa44.signature_len()],
        };
        let all_zero_public_key = vec![0u8; MlDsaSuite::MlDsa44.public_key_len()];
        let err = signed
            .verify(&all_zero_public_key)
            .expect_err("all-zero public key must fail before backend verification");
        match err {
            Error::PostQuantum(message) => {
                assert!(message.contains("all zero"), "unexpected error: {message}");
            }
            other => panic!("expected all-zero public key error, got {other:?}"),
        }
    }
    #[test]
    fn revocation_store_materializes_empty_ledger_on_load() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("nested/revocations.norito");
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let mut store = TicketRevocationStore::load(&path, limits, now).expect("create ledger");
        assert_eq!(store.len(now).expect("len"), 0);
        assert!(
            std::fs::metadata(&path).expect("ledger metadata").len() > 0,
            "startup must materialize a parseable durable snapshot"
        );
        drop(store);
        let mut reloaded = TicketRevocationStore::load(&path, limits, now).expect("reload ledger");
        assert_eq!(reloaded.len(now).expect("len"), 0);
    }
    #[test]
    fn a_full_revocation_store_can_be_reopened() {
        fn fingerprint(index: usize) -> [u8; 32] {
            *blake3::hash(&index.to_be_bytes()).as_bytes()
        }
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let expires_at = now + Duration::from_secs(300);
        let directory = tempdir().expect("tempdir");
        for capacity in [1, 100, TICKET_REVOCATION_STORE_MAX_ENTRIES_V1] {
            let path = directory.path().join(format!("full-{capacity}.norito"));
            let limits = TicketRevocationStoreLimits::new(capacity, Duration::from_secs(300))
                .expect("limits");
            let mut store = TicketRevocationStore::load(&path, limits, now).expect("create");
            // One write for each entry would take minutes. The last one writes them all.
            store.records.extend(
                (1..capacity).map(|index| (fingerprint(index), RevokedTicketRecord { expires_at })),
            );
            let status = |store: &mut TicketRevocationStore, index| {
                store
                    .insert(fingerprint(index), expires_at, now)
                    .expect("insert")
                    .status
            };
            assert_eq!(
                status(&mut store, 0),
                TicketRevocationInsertStatus::Accepted
            );
            drop(store);
            let mut reopened = TicketRevocationStore::load(&path, limits, now)
                .unwrap_or_else(|error| panic!("reopen {capacity} entries: {error}"));
            assert_eq!(reopened.len(now).expect("len"), capacity);
            for index in [0, capacity - 1] {
                assert_eq!(
                    status(&mut reopened, index),
                    TicketRevocationInsertStatus::Duplicate
                );
            }
            assert_eq!(
                status(&mut reopened, capacity),
                TicketRevocationInsertStatus::Capacity
            );
        }
    }
    #[test]
    fn a_reopened_store_reports_a_clock_that_was_ahead() {
        let directory = tempdir().expect("tempdir");
        let path = directory.path().join("clock-lead.norito");
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(60)).expect("limits");
        let ahead = UNIX_EPOCH + Duration::from_secs(10_000);
        let mut store = TicketRevocationStore::load(&path, limits, ahead).expect("create");
        store.purge_expired(ahead).expect("work at that time");
        assert_eq!(store.clock_lead(ahead), Duration::ZERO);
        assert_eq!(
            store.clock_lead(ahead + Duration::from_secs(1)),
            Duration::ZERO
        );
        drop(store);
        let corrected = UNIX_EPOCH + Duration::from_secs(4_000);
        let store = TicketRevocationStore::load(&path, limits, corrected).expect("reopen");
        assert_eq!(store.clock_lead(corrected), Duration::from_secs(6_000));
    }
    /// A machine without a battery clock starts, and the time service corrects it afterwards.
    #[test]
    fn a_start_with_a_wrong_clock_neither_blocks_the_store_nor_forgets_a_ticket() {
        let directory = tempdir().expect("tempdir");
        let path = directory.path().join("wrong-start.norito");
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let ahead = now + Duration::from_secs(86_400);
        let (spent, fresh) = (ticket_with_expiry(1_100, 1), ticket_with_expiry(1_110, 2));
        let status = |store: &mut TicketRevocationStore, ticket| {
            store
                .revoke_ticket_payload(ticket, now)
                .expect("revoke")
                .status
        };
        let mut store = TicketRevocationStore::load(&path, limits, now).expect("create");
        assert_eq!(
            status(&mut store, &spent),
            TicketRevocationInsertStatus::Accepted
        );
        drop(store);
        drop(TicketRevocationStore::load(&path, limits, ahead).expect("a start a day ahead"));
        let mut store = TicketRevocationStore::load(&path, limits, ahead).expect("a restart");
        assert_eq!(store.clock_lead(now), Duration::ZERO);
        assert_eq!(
            status(&mut store, &spent),
            TicketRevocationInsertStatus::Duplicate
        );
        assert_eq!(
            status(&mut store, &fresh),
            TicketRevocationInsertStatus::Accepted
        );
    }
    #[test]
    fn revocation_store_high_watermark_prevents_clock_rollback_replay() {
        let initial = UNIX_EPOCH + Duration::from_secs(1_000);
        let expiry = UNIX_EPOCH + Duration::from_secs(1_100);
        let rollback = UNIX_EPOCH + Duration::from_secs(1_050);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("clock-rollback.norito");
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let ticket = ticket_with_expiry(1_100, 0xA5);
        {
            let mut store = TicketRevocationStore::load(&path, limits, initial).expect("load");
            assert_eq!(
                store
                    .revoke_ticket_payload(&ticket, initial)
                    .expect("initial revocation")
                    .status,
                TicketRevocationInsertStatus::Accepted
            );
            assert_eq!(store.purge_expired(expiry).expect("purge at expiry"), 1);
            assert_eq!(
                store
                    .revoke_ticket_payload(&ticket, rollback)
                    .expect("rollback insertion status")
                    .status,
                TicketRevocationInsertStatus::Expired,
                "a regressed clock must not reopen a consumed ticket"
            );
        }
        let mut reloaded =
            TicketRevocationStore::load(&path, limits, rollback).expect("rollback reload");
        assert_eq!(
            reloaded
                .revoke_ticket_payload(&ticket, rollback)
                .expect("restart rollback insertion status")
                .status,
            TicketRevocationInsertStatus::Expired,
            "the durable high-water mark must survive restart"
        );
    }
    #[test]
    fn revocation_queries_do_not_write_and_rollback_fails_closed() {
        let initial = UNIX_EPOCH + Duration::from_secs(1_000);
        let expiry = UNIX_EPOCH + Duration::from_secs(1_100);
        let rollback = UNIX_EPOCH + Duration::from_secs(1_050);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("query-clock-high-water.norito");
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let ticket = ticket_with_expiry(1_100, 0xA5);
        {
            let mut store = TicketRevocationStore::load(&path, limits, initial).expect("load");
            store
                .revoke_ticket_payload(&ticket, initial)
                .expect("initial revocation");
            let snapshot_before_query = std::fs::read(&path).expect("read snapshot before query");
            assert!(
                !store
                    .is_ticket_payload_revoked(&ticket, expiry)
                    .expect("expiry query")
            );
            assert_eq!(store.len(expiry).expect("active length at expiry"), 0);
            assert_eq!(
                std::fs::read(&path).expect("read snapshot after query"),
                snapshot_before_query,
                "read-only queries must not force an atomic snapshot rewrite"
            );
        }
        let mut reloaded =
            TicketRevocationStore::load(&path, limits, rollback).expect("rollback reload");
        assert!(
            reloaded
                .is_ticket_payload_revoked(&ticket, rollback)
                .expect("rollback query"),
            "the retained revocation must become active again after rollback"
        );
        assert_eq!(
            reloaded
                .revoke_ticket_payload(&ticket, rollback)
                .expect("rollback revocation")
                .status,
            TicketRevocationInsertStatus::Duplicate
        );
    }
    #[test]
    fn revocation_store_durably_observes_rejected_insert_time() {
        let initial = UNIX_EPOCH + Duration::from_secs(1_000);
        let observed = UNIX_EPOCH + Duration::from_mins(20);
        let rollback = UNIX_EPOCH + Duration::from_secs(1_050);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("rejected-clock-high-water.norito");
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let ticket = ticket_with_expiry(1_200, 0xA5);
        {
            let mut store = TicketRevocationStore::load(&path, limits, initial).expect("load");
            assert_eq!(
                store
                    .revoke_ticket_payload(&ticket, observed)
                    .expect("expired revocation")
                    .status,
                TicketRevocationInsertStatus::Expired
            );
        }
        let mut reloaded =
            TicketRevocationStore::load(&path, limits, rollback).expect("rollback reload");
        assert_eq!(
            reloaded
                .revoke_ticket_payload(&ticket, rollback)
                .expect("rollback revocation")
                .status,
            TicketRevocationInsertStatus::Expired
        );
    }
    #[test]
    fn revocation_store_retries_dirty_snapshot_after_failed_write() {
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let ticket = ticket_with_expiry(1_120, 0xA5);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("dirty-retry.norito");
        let mut store = TicketRevocationStore::load(&path, limits, now).expect("load");
        let blocker = std::fs::File::open(&path).expect("open original snapshot");
        blocker.try_lock().expect("block publication before rename");
        let error = store
            .revoke_ticket_payload(&ticket, now)
            .expect_err("the first snapshot write must fail");
        assert!(matches!(error, TicketRevocationStoreError::Io(_)));
        drop(blocker);

        assert!(
            store
                .is_ticket_payload_revoked(&ticket, now)
                .expect("a later query must retry the dirty snapshot")
        );
        drop(store);

        let mut reloaded = TicketRevocationStore::load(&path, limits, now).expect("reload");
        assert!(
            reloaded
                .is_ticket_payload_revoked(&ticket, now)
                .expect("failed-write revocation must survive restart after retry")
        );
    }
    #[test]
    fn revocation_store_preserves_subsecond_expiry_and_high_watermark() {
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let initial = UNIX_EPOCH + Duration::new(1_000, 100_000_000);
        let expiry = UNIX_EPOCH + Duration::new(1_100, 500_000_000);
        let before_expiry = UNIX_EPOCH + Duration::new(1_100, 250_000_000);
        let ticket = ticket_with_expiry(1_101, 0xA5);
        let fingerprint = ticket.revocation_fingerprint();
        let dir = tempdir().expect("tempdir");
        let expiry_path = dir.path().join("subsecond-expiry.norito");
        {
            let mut store =
                TicketRevocationStore::load(&expiry_path, limits, initial).expect("load");
            assert_eq!(
                store
                    .insert(fingerprint, expiry, initial)
                    .expect("revoke ticket fingerprint")
                    .status,
                TicketRevocationInsertStatus::Accepted
            );
        }
        let mut reloaded = TicketRevocationStore::load(&expiry_path, limits, before_expiry)
            .expect("reload before subsecond expiry");
        assert!(
            reloaded
                .is_revoked_fingerprint(&fingerprint, before_expiry)
                .expect("ticket remains revoked")
        );
        assert_eq!(
            reloaded
                .insert(fingerprint, expiry, before_expiry)
                .expect("duplicate revocation")
                .status,
            TicketRevocationInsertStatus::Duplicate
        );
        drop(reloaded);

        let high_water_path = dir.path().join("subsecond-high-water.norito");
        let observed = UNIX_EPOCH + Duration::new(1_200, 500_000_000);
        let rollback = UNIX_EPOCH + Duration::new(1_200, 250_000_000);
        let rollback_expiry = UNIX_EPOCH + Duration::new(1_200, 400_000_000);
        let rollback_ticket = ticket_with_expiry(1_201, 0x5A);
        let rollback_fingerprint = rollback_ticket.revocation_fingerprint();
        {
            let mut store =
                TicketRevocationStore::load(&high_water_path, limits, initial).expect("load");
            assert_eq!(
                store
                    .insert(fingerprint, observed, observed)
                    .expect("expired observation")
                    .status,
                TicketRevocationInsertStatus::Expired
            );
        }
        let mut reloaded = TicketRevocationStore::load(&high_water_path, limits, rollback)
            .expect("reload after subsecond rollback");
        assert_eq!(
            reloaded
                .insert(rollback_fingerprint, rollback_expiry, rollback)
                .expect("rollback revocation")
                .status,
            TicketRevocationInsertStatus::Expired
        );
    }
    #[test]
    fn revocation_store_fails_closed_without_evicting_active_records() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("revocations.norito");
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let mut store = TicketRevocationStore::load(&path, limits, now).expect("load");
        let ticket_a = ticket_with_expiry(1_120, 0xAA);
        let ticket_b = ticket_with_expiry(1_140, 0xBB);
        let ticket_c = ticket_with_expiry(1_160, 0xCC);
        let outcome_a = store
            .revoke_ticket_payload(&ticket_a, now)
            .expect("insert a");
        assert_eq!(outcome_a.status, TicketRevocationInsertStatus::Accepted);
        let outcome_b = store
            .revoke_ticket_payload(&ticket_b, now)
            .expect("insert b");
        assert_eq!(outcome_b.status, TicketRevocationInsertStatus::Accepted);
        let outcome_c = store
            .revoke_ticket_payload(&ticket_c, now)
            .expect("insert c");
        assert_eq!(
            outcome_c.status,
            TicketRevocationInsertStatus::Capacity,
            "a full store must reject new consumption records"
        );
        assert!(
            store
                .is_ticket_payload_revoked(&ticket_a, now)
                .expect("ticket a")
        );
        assert!(
            store
                .is_ticket_payload_revoked(&ticket_b, now)
                .expect("ticket b")
        );
        assert!(
            !store
                .is_ticket_payload_revoked(&ticket_c, now)
                .expect("ticket c")
        );
        assert_eq!(store.len(now).expect("active entries"), 2);
        let reload_now = UNIX_EPOCH + Duration::from_secs(1_250);
        drop(store);
        let mut reloaded =
            TicketRevocationStore::load(&path, limits, reload_now).expect("reload from disk");
        assert_eq!(
            reloaded.len(reload_now).expect("reloaded len"),
            0,
            "expired entries must be pruned on load"
        );
    }
    #[test]
    fn revocation_store_load_rejects_over_capacity_snapshot() {
        let now = UNIX_EPOCH + Duration::from_secs(2_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("revocations.norito");
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let old = [0x01; 32];
        let middle = [0x02; 32];
        let newest = [0x03; 32];
        write_revocation_snapshot(
            &path,
            vec![
                TicketRevocationSnapshotEntry {
                    fingerprint: old,
                    expires_at_secs: 2_120,
                    expires_at_nanos: 0,
                },
                TicketRevocationSnapshotEntry {
                    fingerprint: middle,
                    expires_at_secs: 2_160,
                    expires_at_nanos: 0,
                },
                TicketRevocationSnapshotEntry {
                    fingerprint: newest,
                    expires_at_secs: 2_220,
                    expires_at_nanos: 0,
                },
            ],
        );
        let err =
            TicketRevocationStore::load(&path, limits, now).expect_err("snapshot must fail closed");
        assert_eq!(
            err,
            TicketRevocationStoreError::Parse("revocation snapshot exceeds capacity".to_owned())
        );
    }
    #[test]
    fn revocation_store_load_rejects_empty_snapshot() {
        let now = UNIX_EPOCH + Duration::from_secs(2_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("revocations.norito");
        write_private_test_file(&path, b"");
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let err =
            TicketRevocationStore::load(&path, limits, now).expect_err("snapshot must fail closed");
        assert_eq!(
            err,
            TicketRevocationStoreError::Parse("revocation snapshot is empty".to_owned())
        );
    }
    #[test]
    fn revocation_store_rejects_noncanonical_snapshot_nanoseconds() {
        let now = UNIX_EPOCH + Duration::from_secs(2_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("noncanonical-nanoseconds.norito");
        let snapshot = TicketRevocationSnapshot {
            version: REVOCATION_SNAPSHOT_VERSION_V1,
            high_watermark_secs: 2_000,
            high_watermark_nanos: 1_000_000_000,
            entries: Vec::new(),
        };
        write_private_test_file(&path, &to_bytes(&snapshot).expect("encode snapshot"));
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(300)).expect("limits");
        let error = TicketRevocationStore::load(&path, limits, now)
            .expect_err("noncanonical nanoseconds must fail closed");
        assert!(matches!(
            error,
            TicketRevocationStoreError::Parse(message)
                if message.contains("noncanonical nanoseconds")
        ));
    }
    #[test]
    fn revocation_store_load_rejects_active_entry_beyond_ttl() {
        let now = UNIX_EPOCH + Duration::from_secs(2_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("revocations.norito");
        write_revocation_snapshot(
            &path,
            vec![TicketRevocationSnapshotEntry {
                fingerprint: [0x31; 32],
                expires_at_secs: 2_120,
                expires_at_nanos: 0,
            }],
        );
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(60)).expect("limits");
        let err =
            TicketRevocationStore::load(&path, limits, now).expect_err("snapshot must fail closed");
        assert!(
            matches!(err, TicketRevocationStoreError::Parse(message) if message.contains("max_ttl"))
        );
    }
    #[test]
    fn revocation_store_load_rejects_duplicate_fingerprints() {
        let now = UNIX_EPOCH + Duration::from_secs(2_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("revocations.norito");
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let fingerprint = [0x44; 32];
        write_revocation_snapshot(
            &path,
            vec![
                TicketRevocationSnapshotEntry {
                    fingerprint,
                    expires_at_secs: 2_120,
                    expires_at_nanos: 0,
                },
                TicketRevocationSnapshotEntry {
                    fingerprint,
                    expires_at_secs: 2_160,
                    expires_at_nanos: 0,
                },
            ],
        );
        let err =
            TicketRevocationStore::load(&path, limits, now).expect_err("duplicate should fail");
        match err {
            TicketRevocationStoreError::Parse(message) => {
                assert!(message.contains("duplicate"));
                assert!(message.contains("fingerprint"));
            }
            other => panic!("expected parse error, got {other:?}"),
        }
    }
    #[test]
    fn revocation_store_load_rejects_overflowing_expiry() {
        let now = UNIX_EPOCH + Duration::from_secs(2_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("revocations.norito");
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        write_revocation_snapshot(
            &path,
            vec![TicketRevocationSnapshotEntry {
                fingerprint: [0x55; 32],
                expires_at_secs: u64::MAX,
                expires_at_nanos: 0,
            }],
        );
        let err =
            TicketRevocationStore::load(&path, limits, now).expect_err("overflow should fail");
        match err {
            TicketRevocationStoreError::Parse(message) => {
                assert!(message.contains("expiry"));
                assert!(message.contains("overflows"));
            }
            other => panic!("expected parse error, got {other:?}"),
        }
    }
    #[test]
    fn revocation_store_rejects_ttl_overflow_and_expiry() {
        let now = UNIX_EPOCH + Duration::from_secs(5_000);
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(60)).expect("limits");
        let mut store = TicketRevocationStore::in_memory(limits).expect("store");
        let future = ticket_with_expiry(5_200, 0x01);
        let overdue = ticket_with_expiry(4_900, 0x02);
        let too_long = store.revoke_ticket_payload(&future, now).expect("insert");
        assert_eq!(too_long.status, TicketRevocationInsertStatus::TtlExceeded);
        assert_eq!(store.len(now).expect("len"), 0);
        let expired = store
            .revoke_ticket_payload(&overdue, now)
            .expect("insert overdue");
        assert_eq!(expired.status, TicketRevocationInsertStatus::Expired);
        assert_eq!(store.len(now).expect("len"), 0);
    }
    #[test]
    fn revocation_store_rejects_unrepresentable_ticket_expiry_without_panic() {
        let now = UNIX_EPOCH + Duration::from_secs(5_000);
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(60)).expect("limits");
        let mut store = TicketRevocationStore::in_memory(limits).expect("store");
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: u64::MAX,
            client_nonce: [0u8; 32],
            solution: [0u8; 32],
        };
        let err = store
            .revoke_ticket_payload(&ticket, now)
            .expect_err("overflowed ticket payload expiry should fail closed");
        assert!(matches!(
            err,
            TicketRevocationStoreError::ExpiryTimestampOverflow(u64::MAX)
        ));
        assert_eq!(store.len(now).expect("len"), 0);
    }
    #[test]
    fn revocation_store_purges_and_persists() {
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("revocations.norito");
        let limits = TicketRevocationStoreLimits::new(3, Duration::from_secs(180)).expect("limits");
        let mut store = TicketRevocationStore::load(&path, limits, now).expect("load");
        let short = ticket_with_expiry(10_050, 0x10);
        let long = ticket_with_expiry(10_140, 0x20);
        store
            .revoke_ticket_payload(&short, now)
            .expect("short insert");
        store
            .revoke_ticket_payload(&long, now)
            .expect("long insert");
        let later = UNIX_EPOCH + Duration::from_secs(10_120);
        let removed = store.purge_expired(later).expect("purge");
        assert_eq!(removed, 1);
        assert!(
            store
                .is_ticket_payload_revoked(&long, later)
                .expect("long ticket")
        );
        assert!(
            !store
                .is_ticket_payload_revoked(&short, later)
                .expect("short ticket")
        );
        drop(store);
        let mut reloaded =
            TicketRevocationStore::load(&path, limits, later).expect("reload after purge");
        assert_eq!(reloaded.len(later).expect("reloaded len"), 1);
        assert!(
            reloaded
                .is_ticket_payload_revoked(&long, later)
                .expect("reloaded long ticket")
        );
    }
    #[test]
    fn revocation_store_handles_canonical_ticket_payload() {
        let now = UNIX_EPOCH + Duration::from_mins(200);
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(600)).expect("limits");
        let mut store = TicketRevocationStore::in_memory(limits).expect("store");
        let ticket = Ticket {
            version: 1,
            difficulty: 0,
            expires_at: 12_120,
            client_nonce: [0xAB; 32],
            solution: [0xCD; 32],
        };
        let first = store
            .revoke_ticket_payload(&ticket, now)
            .expect("first insert should succeed");
        assert_eq!(first.status, TicketRevocationInsertStatus::Accepted);
        let duplicate = store
            .revoke_ticket_payload(&ticket, now)
            .expect("duplicate insert should succeed");
        assert_eq!(duplicate.status, TicketRevocationInsertStatus::Duplicate);
    }
    #[test]
    fn raw_ticket_revocation_rejects_replay_and_persists() {
        let now = UNIX_EPOCH + Duration::from_secs(2_000);
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("revocations.norito");
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(600)).expect("limits");
        let mut store = TicketRevocationStore::load(&path, limits, now).expect("load");
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: 2_300,
            client_nonce: [0x10; 32],
            solution: [0x20; 32],
        };
        let first = store
            .revoke_ticket_payload(&ticket, now)
            .expect("first revocation");
        assert_eq!(first.status, TicketRevocationInsertStatus::Accepted);
        let duplicate = store
            .revoke_ticket_payload(&ticket, now)
            .expect("duplicate revocation");
        assert_eq!(duplicate.status, TicketRevocationInsertStatus::Duplicate);
        let later = now + Duration::from_secs(30);
        drop(store);
        let mut reloaded =
            TicketRevocationStore::load(&path, limits, later).expect("reload revocations");
        assert!(
            reloaded
                .is_ticket_payload_revoked(&ticket, later)
                .expect("persisted revocation")
        );
    }
    #[test]
    fn revocation_store_capacity_never_makes_consumed_ticket_replayable() {
        let now = UNIX_EPOCH + Duration::from_secs(8_000);
        let limits = TicketRevocationStoreLimits::new(1, Duration::from_secs(300)).expect("limits");
        let mut store = TicketRevocationStore::in_memory(limits).expect("store");
        let mk_ticket = |expires_at_secs: u64, nonce: u8| Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at: expires_at_secs,
            client_nonce: [nonce; 32],
            solution: [nonce.wrapping_add(1); 32],
        };
        let ticket_a = mk_ticket(8_120, 0x01);
        let ticket_b = mk_ticket(8_140, 0x02);
        assert_eq!(
            store
                .revoke_ticket_payload(&ticket_a, now)
                .expect("accept ticket a")
                .status,
            TicketRevocationInsertStatus::Accepted
        );
        assert_eq!(
            store
                .revoke_ticket_payload(&ticket_b, now)
                .expect("reject ticket b")
                .status,
            TicketRevocationInsertStatus::Capacity
        );
        assert!(
            store
                .is_ticket_payload_revoked(&ticket_a, now)
                .expect("ticket a query"),
            "accepted ticket must remain consumed"
        );
        assert!(
            !store
                .is_ticket_payload_revoked(&ticket_b, now)
                .expect("ticket b query"),
            "rejected ticket must not displace active consumption state"
        );
        assert_eq!(
            store
                .revoke_ticket_payload(&ticket_a, now)
                .expect("ticket a remains consumed")
                .status,
            TicketRevocationInsertStatus::Duplicate
        );
    }
    #[test]
    fn signed_ticket_replay_rejected_after_reload() {
        use soranet_pq::generate_mldsa_keypair_from_os as generate_mldsa_keypair;
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("keygen");
        let now = UNIX_EPOCH + Duration::from_mins(700);
        let limits = TicketRevocationStoreLimits::new(8, Duration::from_secs(600)).expect("limits");
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("replay_store.norito");
        let mut store = TicketRevocationStore::load(&path, limits, now).expect("store");
        let descriptor = [0xAA; 32];
        let expires_at = now.duration_since(UNIX_EPOCH).expect("epoch").as_secs() + 120;
        let ticket = Ticket {
            version: Ticket::VERSION,
            difficulty: 0,
            expires_at,
            client_nonce: ticket_binding_commitment(&descriptor, &RELAY_A, &TRANSCRIPT),
            solution: [0u8; 32],
        };
        let signed =
            SignedTicket::sign(ticket, &RELAY_A, &TRANSCRIPT, keypair.secret_key()).expect("sign");
        signed.verify(keypair.public_key()).expect("signature");
        assert_eq!(
            store
                .revoke_ticket_payload(&signed.ticket, now)
                .expect("first revocation")
                .status,
            TicketRevocationInsertStatus::Accepted
        );
        assert_eq!(
            store
                .revoke_ticket_payload(&signed.ticket, now)
                .expect("duplicate revocation")
                .status,
            TicketRevocationInsertStatus::Duplicate
        );
        let later = now + Duration::from_secs(30);
        drop(store);
        let mut reloaded =
            TicketRevocationStore::load(&path, limits, later).expect("reload from disk");
        assert!(
            reloaded
                .is_ticket_payload_revoked(&signed.ticket, later)
                .expect("replay persists across reload")
        );
    }
    #[test]
    fn revocation_store_rejects_concurrent_ledger_owner() {
        let now = UNIX_EPOCH + Duration::from_mins(1000);
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(120)).expect("limits");
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("single_owner.norito");
        let owner = TicketRevocationStore::load(&path, limits, now).expect("first owner");
        let error = TicketRevocationStore::load(&path, limits, now)
            .expect_err("a second ledger owner must fail closed");
        assert!(
            matches!(&error, TicketRevocationStoreError::Io(message) if message.contains("exclusive replay-ledger lock")),
            "unexpected concurrent-owner error: {error:?}"
        );
        drop(owner);
        TicketRevocationStore::load(&path, limits, now).expect("lock released with owner");
    }
    #[cfg(unix)]
    #[test]
    fn revocation_store_permanently_refuses_replaced_lock() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let limits = TicketRevocationStoreLimits::new(2, Duration::from_secs(120)).unwrap();
        let dir = tempdir().unwrap();
        let path = dir.path().join("tickets.nrt");
        let sidecar = dir.path().join("tickets.nrt.lock");
        let saved = dir.path().join("saved.lock");
        let mut stale = TicketRevocationStore::load(&path, limits, now).unwrap();
        std::fs::rename(&sidecar, &saved).unwrap();
        let mut current = TicketRevocationStore::load(&path, limits, now).unwrap();
        let ticket = ticket_with_expiry(1_060, 0xAB);
        assert_eq!(
            current.revoke_ticket_payload(&ticket, now).unwrap().status,
            TicketRevocationInsertStatus::Accepted
        );
        let committed = std::fs::read(&path).unwrap();
        assert!(matches!(
            stale.is_ticket_payload_revoked(&ticket, now),
            Err(TicketRevocationStoreError::Io(_))
        ));
        drop(current);
        std::fs::rename(saved, sidecar).unwrap();
        assert!(stale.len(now).is_err());
        assert!(stale.purge_expired(now).is_err());
        assert!(stale.revoke_ticket_payload(&ticket, now).is_err());
        assert!(stale.records.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), committed);
        drop(stale);
        let mut recovered = TicketRevocationStore::load(&path, limits, now).unwrap();
        assert!(recovered.is_ticket_payload_revoked(&ticket, now).unwrap());
    }
    #[test]
    fn revocation_store_debug_only_reports_capacity_and_count() {
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(120)).unwrap();
        let mut store = TicketRevocationStore::in_memory(limits).unwrap();
        store
            .revoke_ticket_payload(&ticket_with_expiry(60, 0xAB), UNIX_EPOCH)
            .unwrap();
        assert_eq!(
            format!("{store:?}"),
            "TicketRevocationStore { capacity: 4, records: 1, .. }"
        );
    }
}

#[cfg(test)]
mod captured_schema_tests;
